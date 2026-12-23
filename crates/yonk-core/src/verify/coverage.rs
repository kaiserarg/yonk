//! Refine the static test map with coverage from a full test run. Owned by
//! bead `yonk-85m.2`.
//!
//! The static map ([`TestMap`]) can't see dependencies made at run time:
//! `importlib.import_module(name)`, `import(\`./plugins/${name}\`)`, a Go
//! registry filled from a package variable. Coverage of a full run can: if test `T`
//! executed the body of function `f`, a change to `f` may change `T`.
//!
//! 1. Parse a report into [`CoverageRecord`]s (which lines a test executed in
//!    which file): [`parse_lcov`] (`lcov.info`, from Istanbul/c8/Vitest/Jest,
//!    `coverage lcov`, ...), [`parse_coverage_py`] (`coverage json
//!    --show-contexts`, per-test with `--cov-context=test` or
//!    `dynamic_context = test_function`), [`parse_cobertura`] (`coverage
//!    xml` and other Cobertura reports: no per-test contexts, so one report
//!    per test run) and [`parse_go_cover`] (`go test
//!    -coverprofile`, one profile per test package; use `-coverpkg=./...` so
//!    other packages are instrumented too).
//! 2. [`CoverageMap::add`] resolves report paths and test ids against the
//!    [`TestMap`] and attributes covered lines to the entities of the current
//!    source ([`crate::parse::parse_entities`]).
//! 3. [`TestMap::affected_with_coverage`] is [`TestMap::affected`] plus every
//!    test that executed a changed function or method, or, for any other
//!    change (top-level code, constants, types, class headers, whole files),
//!    every test that executed any line of the changed file.
//!
//! Coverage only ever adds tests to the static selection, so stale or
//! partial coverage can cost extra tests found, never a test the static map
//! selects. Lines are attributed against the working tree: run coverage on
//! the base the changes are measured against, or lines may drift.
//!
//! Python executes `def` lines (and decorators, defaults) at import, so for
//! Python functions only the lines after the `def` line count as executing
//! the function; a one-line function counts its only line.

use super::{normalize_path, ChangedEntity, Selection, TestFile, TestMap};
use crate::parse::parse_entities;
use crate::{EntityKind, Language};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

/// Lines one test (or an unattributed run) executed in one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageRecord {
    /// The test id as the report names it (`TN:` in lcov, a coverage.py
    /// context), or `None` if the report doesn't say.
    pub test: Option<String>,
    /// The source path as the report names it (absolute, relative or, for
    /// Go, an import path).
    pub file: String,
    /// Executed lines, 1-based, as sorted, disjoint, inclusive ranges.
    pub lines: Vec<(u32, u32)>,
}

/// A coverage report that could not be read.
#[derive(Debug, thiserror::Error)]
pub enum CoverageError {
    #[error("{format} line {line}: {reason}")]
    Malformed {
        format: &'static str,
        line: usize,
        reason: &'static str,
    },
    #[error("coverage.py JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("coverage.py JSON: {0}")]
    Shape(&'static str),
}

/// Sort and merge ranges, dropping empty ones and line 0.
fn normalize_ranges(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.retain(|&(a, b)| a <= b && b > 0);
    for r in &mut ranges {
        r.0 = r.0.max(1);
    }
    ranges.sort_unstable();
    let mut out: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        match out.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Parse an lcov tracefile. Only `TN:`, `SF:`, `DA:` and `end_of_record`
/// matter; other lines are ignored. A `DA:` count of zero is not executed.
pub fn parse_lcov(text: &str) -> Result<Vec<CoverageRecord>, CoverageError> {
    let bad = |line, reason| CoverageError::Malformed {
        format: "lcov",
        line,
        reason,
    };
    let mut records = Vec::new();
    let mut test: Option<String> = None;
    let mut current: Option<(String, Vec<(u32, u32)>)> = None;
    let flush = |records: &mut Vec<CoverageRecord>,
                 test: &Option<String>,
                 current: &mut Option<(String, Vec<(u32, u32)>)>| {
        if let Some((file, lines)) = current.take() {
            records.push(CoverageRecord {
                test: test.clone(),
                file,
                lines: normalize_ranges(lines),
            });
        }
    };
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if let Some(name) = line.strip_prefix("TN:") {
            flush(&mut records, &test, &mut current);
            let name = name.trim();
            test = (!name.is_empty()).then(|| name.to_string());
        } else if let Some(file) = line.strip_prefix("SF:") {
            flush(&mut records, &test, &mut current);
            let file = file.trim();
            if file.is_empty() {
                return Err(bad(n, "empty SF path"));
            }
            current = Some((file.to_string(), Vec::new()));
        } else if let Some(da) = line.strip_prefix("DA:") {
            let Some((_, lines)) = current.as_mut() else {
                return Err(bad(n, "DA outside a SF record"));
            };
            let mut parts = da.split(',');
            let no = parts
                .next()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .ok_or_else(|| bad(n, "bad DA line number"))?;
            let count = parts
                .next()
                .and_then(|s| s.trim().parse::<f64>().ok())
                .ok_or_else(|| bad(n, "bad DA count"))?;
            if count > 0.0 {
                lines.push((no, no));
            }
        } else if line == "end_of_record" {
            flush(&mut records, &test, &mut current);
        }
    }
    flush(&mut records, &test, &mut current);
    Ok(records)
}

/// Parse `coverage json` output. With `--show-contexts`, each file's
/// `contexts` map (line -> contexts) gives one record per test context;
/// the empty context (import time, outside any test) has no test. Without
/// it, each file's `executed_lines` is one record with no test.
pub fn parse_coverage_py(json: &str) -> Result<Vec<CoverageRecord>, CoverageError> {
    let value: serde_json::Value = serde_json::from_str(json)?;
    let files = value
        .get("files")
        .and_then(|f| f.as_object())
        .ok_or(CoverageError::Shape("no \"files\" object"))?;
    let mut records = Vec::new();
    for (file, data) in files {
        if let Some(contexts) = data.get("contexts").and_then(|c| c.as_object()) {
            let mut by_test: HashMap<Option<String>, Vec<(u32, u32)>> = HashMap::new();
            for (line, ctxs) in contexts {
                let Ok(no) = line.parse::<u32>() else {
                    return Err(CoverageError::Shape("non-numeric context line"));
                };
                let ctxs = ctxs
                    .as_array()
                    .ok_or(CoverageError::Shape("context list is not an array"))?;
                for ctx in ctxs {
                    let ctx = ctx
                        .as_str()
                        .ok_or(CoverageError::Shape("context is not a string"))?;
                    by_test.entry(context_test(ctx)).or_default().push((no, no));
                }
            }
            let mut tests: Vec<_> = by_test.into_iter().collect();
            tests.sort_by(|a, b| a.0.cmp(&b.0));
            for (test, lines) in tests {
                records.push(CoverageRecord {
                    test,
                    file: file.clone(),
                    lines: normalize_ranges(lines),
                });
            }
        } else {
            let lines = data
                .get("executed_lines")
                .and_then(|l| l.as_array())
                .ok_or(CoverageError::Shape("file has no executed_lines"))?;
            let mut out = Vec::with_capacity(lines.len());
            for l in lines {
                let no = l
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or(CoverageError::Shape("executed line is not a number"))?;
                out.push((no, no));
            }
            records.push(CoverageRecord {
                test: None,
                file: file.clone(),
                lines: normalize_ranges(out),
            });
        }
    }
    Ok(records)
}

/// Parse a Cobertura XML report: `coverage xml` (coverage.py), and the same
/// format from other tools (Istanbul's `cobertura` reporter, gcovr, ...).
///
/// Each `<class filename="...">` lists `<line number="N" hits="H"/>`
/// elements (also inside `<methods>`); a line with `hits="0"` is not
/// executed. A file named by several classes is one record. Cobertura has no
/// per-test contexts, so every record has no test: pass the test that
/// produced the report as `default_test` to [`CoverageMap::add`], or use
/// [`parse_coverage_py`] with `--show-contexts` for a per-test map.
///
/// coverage.py writes file names relative to a `<source>` directory. With
/// exactly one source, a relative file name is joined to it (the resolver
/// then strips the repo root, or matches the longest known suffix); with
/// none or several, the file name is kept as written.
pub fn parse_cobertura(xml: &str) -> Result<Vec<CoverageRecord>, CoverageError> {
    let mut sources: Vec<String> = Vec::new();
    let mut by_file: HashMap<String, Vec<(u32, u32)>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    let mut seen_root = false;
    let mut in_source = false;
    for item in XmlItems::new(xml) {
        let (pos, item) = item?;
        let bad = |reason| CoverageError::Malformed {
            format: "cobertura",
            line: line_at(xml, pos),
            reason,
        };
        match item {
            XmlItem::Text(text) => {
                if in_source {
                    let text = unescape(text.trim()).ok_or_else(|| bad("bad entity"))?;
                    if !text.is_empty() {
                        sources.push(text);
                    }
                }
            }
            XmlItem::Open { name, attrs, empty } => {
                in_source = false;
                match name {
                    "coverage" => seen_root = true,
                    "source" if !empty => in_source = true,
                    "class" => {
                        let file = attr(attrs, "filename")
                            .ok_or_else(|| bad("class without a filename"))?
                            .ok_or_else(|| bad("bad entity"))?;
                        if file.is_empty() {
                            return Err(bad("empty class filename"));
                        }
                        if !by_file.contains_key(&file) {
                            by_file.insert(file.clone(), Vec::new());
                            order.push(file.clone());
                        }
                        current = (!empty).then_some(file);
                    }
                    "line" => {
                        let Some(file) = current.as_ref() else {
                            return Err(bad("line outside a class"));
                        };
                        let number = attr(attrs, "number")
                            .and_then(|v| v?.trim().parse::<u32>().ok())
                            .ok_or_else(|| bad("bad line number"))?;
                        let hits = attr(attrs, "hits")
                            .and_then(|v| v?.trim().parse::<f64>().ok())
                            .ok_or_else(|| bad("bad hits"))?;
                        if hits > 0.0 {
                            if let Some(lines) = by_file.get_mut(file) {
                                lines.push((number, number));
                            }
                        }
                    }
                    _ => {}
                }
            }
            XmlItem::Close(name) => {
                in_source = false;
                if name == "class" {
                    current = None;
                }
            }
        }
    }
    if !seen_root {
        return Err(CoverageError::Shape("no <coverage> element"));
    }
    let source = match sources.as_slice() {
        [one] if one != "." => Some(one.trim_end_matches(['/', '\\'])),
        _ => None,
    };
    Ok(order
        .into_iter()
        .map(|file| {
            let lines = normalize_ranges(by_file.remove(&file).unwrap_or_default());
            let absolute = file.starts_with('/')
                || file.starts_with('\\')
                || file.as_bytes().get(1) == Some(&b':');
            let file = match source {
                Some(src) if !absolute && !src.is_empty() => format!("{src}/{file}"),
                _ => file,
            };
            CoverageRecord {
                test: None,
                file,
                lines,
            }
        })
        .collect())
}

/// 1-based line number of byte offset `pos` in `text`.
fn line_at(text: &str, pos: usize) -> usize {
    text.as_bytes()[..pos.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// One piece of an XML document, as far as [`parse_cobertura`] needs.
enum XmlItem<'a> {
    /// A start or empty-element tag: its name and raw attribute text.
    Open {
        name: &'a str,
        attrs: &'a str,
        empty: bool,
    },
    Close(&'a str),
    /// Character data between tags (CDATA is skipped).
    Text(&'a str),
}

/// A minimal XML scanner: tags, end tags and text, skipping comments,
/// processing instructions, CDATA and declarations. Not a validator; an
/// unterminated construct is an error.
struct XmlItems<'a> {
    text: &'a str,
    pos: usize,
    failed: bool,
}

impl<'a> XmlItems<'a> {
    fn new(text: &'a str) -> Self {
        XmlItems {
            text,
            pos: 0,
            failed: false,
        }
    }

    fn fail(&mut self, at: usize, reason: &'static str) -> Option<<Self as Iterator>::Item> {
        self.failed = true;
        Some(Err(CoverageError::Malformed {
            format: "cobertura",
            line: line_at(self.text, at),
            reason,
        }))
    }
}

impl<'a> Iterator for XmlItems<'a> {
    type Item = Result<(usize, XmlItem<'a>), CoverageError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.failed || self.pos >= self.text.len() {
                return None;
            }
            let start = self.pos;
            let rest = &self.text[start..];
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                self.pos = start + end;
                return Some(Ok((start, XmlItem::Text(&rest[..end]))));
            }
            let skip = [
                ("<!--", "-->"),
                ("<![CDATA[", "]]>"),
                ("<?", "?>"),
                ("<!", ">"),
            ]
            .into_iter()
            .find(|(open, _)| rest.starts_with(open));
            if let Some((open, close)) = skip {
                let Some(end) = rest[open.len()..].find(close) else {
                    return self.fail(start, "unterminated markup");
                };
                self.pos = start + open.len() + end + close.len();
                continue;
            }
            // A tag: find its `>` outside quoted attribute values.
            let mut quote: Option<u8> = None;
            let mut end = None;
            for (i, &b) in rest.as_bytes().iter().enumerate().skip(1) {
                match quote {
                    Some(q) if b == q => quote = None,
                    Some(_) => {}
                    None if b == b'"' || b == b'\'' => quote = Some(b),
                    None if b == b'>' => {
                        end = Some(i);
                        break;
                    }
                    None => {}
                }
            }
            let Some(end) = end else {
                return self.fail(start, "unterminated tag");
            };
            self.pos = start + end + 1;
            let inner = &rest[1..end];
            if let Some(name) = inner.strip_prefix('/') {
                let name = name.trim();
                if name.is_empty() {
                    return self.fail(start, "end tag without a name");
                }
                return Some(Ok((start, XmlItem::Close(name))));
            }
            let (inner, empty) = match inner.strip_suffix('/') {
                Some(i) => (i, true),
                None => (inner, false),
            };
            let name_end = inner
                .find(|c: char| c.is_ascii_whitespace())
                .unwrap_or(inner.len());
            let name = &inner[..name_end];
            if name.is_empty() {
                return self.fail(start, "tag without a name");
            }
            return Some(Ok((
                start,
                XmlItem::Open {
                    name,
                    attrs: &inner[name_end..],
                    empty,
                },
            )));
        }
    }
}

/// The value of attribute `name` in raw attribute text: `None` if absent,
/// `Some(None)` if its entities don't decode.
fn attr(attrs: &str, name: &str) -> Option<Option<String>> {
    let mut rest = attrs;
    loop {
        rest = rest.trim_start();
        let eq = rest.find('=')?;
        let key = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let q = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let close = after[1..].find(q)?;
        let value = &after[1..1 + close];
        if key == name {
            return Some(unescape(value));
        }
        rest = &after[close + 2..];
    }
}

/// Decode XML's predefined and numeric character references; `None` on an
/// unknown or unterminated one.
fn unescape(s: &str) -> Option<String> {
    if !s.contains('&') {
        return Some(s.to_string());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp + 1..];
        let semi = tail.find(';')?;
        let entity = &tail[..semi];
        let c = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(hex) = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok()?
                } else {
                    entity.strip_prefix('#')?.parse::<u32>().ok()?
                };
                char::from_u32(code)?
            }
        };
        out.push(c);
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// The test a coverage.py context names: `tests/test_a.py::test_x|run` (from
/// pytest-cov) or `tests.test_a.test_x` (from `dynamic_context`), with the
/// `|phase` suffix dropped. The empty context is no test.
fn context_test(ctx: &str) -> Option<String> {
    let ctx = ctx.split('|').next().unwrap_or("").trim();
    (!ctx.is_empty()).then(|| ctx.to_string())
}

/// Parse a Go cover profile (`mode: ...` then `file:l.c,l.c stmts count`).
/// Concatenated profiles (several `mode:` lines) are fine. The profile names
/// no test: pass the test package to [`CoverageMap::add`].
pub fn parse_go_cover(text: &str) -> Result<Vec<CoverageRecord>, CoverageError> {
    let bad = |line, reason| CoverageError::Malformed {
        format: "go cover",
        line,
        reason,
    };
    let mut by_file: HashMap<&str, Vec<(u32, u32)>> = HashMap::new();
    let mut order = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with("mode:") {
            continue;
        }
        let mut fields = line.rsplitn(3, ' ');
        let count = fields.next().ok_or_else(|| bad(n, "missing count"))?;
        let stmts = fields.next().ok_or_else(|| bad(n, "missing statements"))?;
        let block = fields.next().ok_or_else(|| bad(n, "missing block"))?;
        let count: u64 = count.parse().map_err(|_| bad(n, "bad count"))?;
        // Unused, but a line cut before its count shifts the fields: part of
        // a path with a space lands here, and the rest could pass as a block.
        stmts.parse::<u64>().map_err(|_| bad(n, "bad statements"))?;
        let (file, range) = block.rsplit_once(':').ok_or_else(|| bad(n, "no ':'"))?;
        let (start, end) = range.split_once(',').ok_or_else(|| bad(n, "no ','"))?;
        let line_of = |pos: &str| -> Option<u32> { pos.split('.').next()?.parse().ok() };
        let (Some(a), Some(b)) = (line_of(start), line_of(end)) else {
            return Err(bad(n, "bad position"));
        };
        if file.is_empty() || a > b {
            return Err(bad(n, "bad block"));
        }
        let lines = by_file.entry(file).or_insert_with(|| {
            order.push(file);
            Vec::new()
        });
        if count > 0 {
            lines.push((a, b));
        }
    }
    Ok(order
        .into_iter()
        .map(|file| CoverageRecord {
            test: None,
            file: file.to_string(),
            lines: normalize_ranges(by_file.remove(file).unwrap_or_default()),
        })
        .collect())
}

/// Tests (map file ids) and the line ranges they executed in one file.
type Hit<'a> = (Vec<u32>, &'a [(u32, u32)]);

/// Which tests executed what, keyed by [`TestMap`] file ids.
#[derive(Debug, Default)]
pub struct CoverageMap {
    /// `(file, function or method name)` -> tests that executed its body.
    entities: HashMap<(u32, String), BTreeSet<u32>>,
    /// Per file: its function and method names (the ones [`Self::entities`]
    /// is precise for).
    functions: HashMap<u32, HashSet<String>>,
    /// Per file: tests that executed any line of it.
    loaded: HashMap<u32, BTreeSet<u32>>,
    unresolved_tests: BTreeSet<String>,
    unresolved_files: BTreeSet<String>,
}

impl CoverageMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attribute `records` to the entities of `map`, whose working tree is
    /// at `root`. A record with no test id goes to `default_test` (for Go,
    /// the test package dir, e.g. `geom`; for an lcov file from one test
    /// file, that file), or is dropped if there is none. Records whose test
    /// or file can't be found in the map are dropped and listed in
    /// [`Self::unresolved_tests`] / [`Self::unresolved_files`].
    pub fn add(
        &mut self,
        map: &TestMap,
        root: &Path,
        records: &[CoverageRecord],
        default_test: Option<&str>,
    ) {
        let resolver = Resolver::new(map, root);
        let mut test_ids: HashMap<&str, Vec<u32>> = HashMap::new();
        // File id -> (tests, lines) to attribute, grouped so each source is
        // parsed once.
        let mut per_file: HashMap<u32, Vec<Hit>> = HashMap::new();
        for rec in records {
            if rec.lines.is_empty() {
                continue;
            }
            let Some(id) = rec.test.as_deref().or(default_test) else {
                self.unresolved_tests.insert(String::new());
                continue;
            };
            let tests = test_ids
                .entry(id)
                .or_insert_with(|| resolver.tests(id))
                .clone();
            if tests.is_empty() {
                self.unresolved_tests.insert(id.to_string());
                continue;
            }
            let Some(file) = resolver.file(&rec.file) else {
                self.unresolved_files.insert(rec.file.clone());
                continue;
            };
            per_file.entry(file).or_default().push((tests, &rec.lines));
        }
        for (file, hits) in per_file {
            let loaded = self.loaded.entry(file).or_default();
            for (tests, _) in &hits {
                loaded.extend(tests.iter().copied());
            }
            let rec = &map.files[file as usize];
            let Some(spans) = function_lines(root, &rec.path, rec.lang) else {
                continue;
            };
            let names = self.functions.entry(file).or_default();
            for (name, _) in &spans {
                names.insert(name.clone());
            }
            for (name, (a, b)) in spans {
                let mut hit_by = BTreeSet::new();
                for (tests, lines) in &hits {
                    if overlaps(lines, a, b) {
                        hit_by.extend(tests.iter().copied());
                    }
                }
                if !hit_by.is_empty() {
                    self.entities
                        .entry((file, name))
                        .or_default()
                        .extend(hit_by);
                }
            }
        }
    }

    /// Test ids from reports that match no test file of the map (`""` for
    /// records with no test and no default).
    pub fn unresolved_tests(&self) -> impl Iterator<Item = &str> {
        self.unresolved_tests.iter().map(String::as_str)
    }

    /// Report paths that match no file of the map.
    pub fn unresolved_files(&self) -> impl Iterator<Item = &str> {
        self.unresolved_files.iter().map(String::as_str)
    }

    /// Tests coverage links to `change` in the file with id `file`.
    fn tests_for(&self, file: u32, change: &ChangedEntity) -> Option<&BTreeSet<u32>> {
        if let Some(name) = change.entity.as_deref() {
            if self.functions.get(&file).is_some_and(|f| f.contains(name)) {
                return self.entities.get(&(file, name.to_string()));
            }
        }
        // Not a function body: whoever ran any of the file may see it.
        self.loaded.get(&file)
    }
}

impl TestMap {
    /// [`TestMap::affected`] plus the tests `coverage` saw executing the
    /// changed functions (or, for other changes, any line of the file).
    pub fn affected_with_coverage(
        &self,
        changes: &[ChangedEntity],
        coverage: &CoverageMap,
    ) -> Selection {
        let mut sel = self.affected(changes);
        let mut tests: BTreeSet<TestFile> = sel.tests.drain(..).collect();
        for change in changes {
            let path = normalize_path(&change.path);
            let Some(&file) = self.index.get(&path) else {
                continue;
            };
            for &t in coverage.tests_for(file, change).into_iter().flatten() {
                let f = &self.files[t as usize];
                if let Some(framework) = f.test {
                    tests.insert(TestFile {
                        path: f.path.clone(),
                        framework,
                    });
                }
            }
        }
        sel.tests = tests.into_iter().collect();
        sel
    }
}

/// Whether sorted disjoint `ranges` touch any line in `a..=b`.
fn overlaps(ranges: &[(u32, u32)], a: u32, b: u32) -> bool {
    // First range that ends at or after `a`.
    let i = ranges.partition_point(|r| r.1 < a);
    ranges.get(i).is_some_and(|r| r.0 <= b)
}

/// The function and method entities of the file at `path` with the lines
/// that executing them covers (1-based, inclusive). `None` if the file
/// can't be read or parsed.
fn function_lines(root: &Path, path: &str, lang: Language) -> Option<Vec<(String, (u32, u32))>> {
    let full = root.join(path);
    if std::fs::metadata(&full).ok()?.len() > super::MAX_FILE_BYTES {
        return None;
    }
    let src = std::fs::read_to_string(full).ok()?;
    let entities = parse_entities(lang, &src).ok()?;
    let starts: Vec<usize> = std::iter::once(0)
        .chain(src.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line_of = |byte: usize| starts.partition_point(|&s| s <= byte) as u32;
    let mut out = Vec::new();
    for e in entities {
        if !matches!(e.kind, EntityKind::Function | EntityKind::Method) {
            continue;
        }
        let text = src.get(e.span.clone()).unwrap_or_default();
        let trimmed = text.trim_end();
        if trimmed.is_empty() {
            continue;
        }
        let first = line_of(e.span.start);
        let mut last = line_of(e.span.start + trimmed.len() - 1);
        let mut start = first;
        if lang == Language::Python {
            // `def` lines run at import: the body starts after the line the
            // `def` is on. Members without a `def` (class attributes) run at
            // import too and are not functions.
            let Some(def) = text.lines().position(|l| {
                let l = l.trim_start();
                l.starts_with("def ") || l.starts_with("async def ")
            }) else {
                continue;
            };
            let def_line = first + def as u32;
            start = if def_line < last {
                def_line + 1
            } else {
                def_line
            };
            last = last.max(start);
        }
        out.push((e.name, (start, last)));
    }
    Some(out)
}

/// Resolves report paths and test ids to [`TestMap`] file ids.
struct Resolver<'a> {
    map: &'a TestMap,
    root: String,
    /// Test files by their id-safe form (`tests_test_a_py`, and without the
    /// extension), for lcov `TN:` names that geninfo sanitized.
    sanitized: HashMap<String, Vec<u32>>,
}

impl<'a> Resolver<'a> {
    fn new(map: &'a TestMap, root: &Path) -> Self {
        let mut sanitized: HashMap<String, Vec<u32>> = HashMap::new();
        for (i, f) in map.files.iter().enumerate() {
            if f.test.is_none() {
                continue;
            }
            let stem = f.path.rsplit_once('.').map_or(f.path.as_str(), |s| s.0);
            for key in [sanitize(&f.path), sanitize(stem)] {
                let ids = sanitized.entry(key).or_default();
                if !ids.contains(&(i as u32)) {
                    ids.push(i as u32);
                }
            }
        }
        Resolver {
            map,
            root: normalize_path(&root.to_string_lossy())
                .trim_end_matches('/')
                .to_string(),
            sanitized,
        }
    }

    fn is_test(&self, id: u32) -> bool {
        self.map.files[id as usize].test.is_some()
    }

    /// The map file a report path names: repo-relative, under `root`, or
    /// the longest path suffix the map knows (reports from another checkout,
    /// Go import paths).
    fn file(&self, path: &str) -> Option<u32> {
        self.find(path, |p| self.map.index.get(p).copied())
    }

    /// Strip `root`, then try `path` and each shorter `/`-suffix of it.
    fn find<T>(&self, path: &str, mut get: impl FnMut(&str) -> Option<T>) -> Option<T> {
        let path = normalize_path(path);
        let mut rel = path.as_str();
        if !self.root.is_empty() {
            if let Some(r) = rel.strip_prefix(&self.root) {
                if let Some(r) = r.strip_prefix('/') {
                    rel = r;
                }
            }
        }
        let mut rest = rel.trim_start_matches('/');
        loop {
            if !rest.is_empty() {
                if let Some(hit) = get(rest) {
                    return Some(hit);
                }
            }
            let (_, tail) = rest.split_once('/')?;
            rest = tail;
        }
    }

    /// The test files a test id names: a test file path (optionally with
    /// `::test` after it), a dotted Python test name, a package dir holding
    /// test files (Go), or an lcov-sanitized path.
    fn tests(&self, id: &str) -> Vec<u32> {
        let id = id.trim();
        let path = id.split("::").next().unwrap_or(id).trim();
        if let Some(t) = self.file(path).filter(|&t| self.is_test(t)) {
            return vec![t];
        }
        // A package dir: every test file directly inside it.
        let in_dir = self.find(path.trim_end_matches('/'), |dir| {
            let prefix = format!("{dir}/");
            let hits: Vec<u32> = self
                .map
                .files
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    f.test.is_some()
                        && f.path
                            .strip_prefix(&prefix)
                            .is_some_and(|rest| !rest.contains('/'))
                })
                .map(|(i, _)| i as u32)
                .collect();
            (!hits.is_empty()).then_some(hits)
        });
        if let Some(hits) = in_dir {
            return hits;
        }
        // `pkg.test_mod.TestClass.test_fn`: the longest dotted prefix that
        // is a test module.
        if !path.contains('/') && path.contains('.') {
            let parts: Vec<&str> = path.split('.').collect();
            for n in (1..=parts.len()).rev() {
                let candidate = format!("{}.py", parts[..n].join("/"));
                if let Some(t) = self.file(&candidate).filter(|&t| self.is_test(t)) {
                    return vec![t];
                }
            }
        }
        self.sanitized
            .get(&sanitize(path))
            .cloned()
            .unwrap_or_default()
    }
}

/// `path` with every character other than ASCII letters and digits
/// replaced by `_`, as geninfo does for `TN:` names.
fn sanitize(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::Framework;
    use std::path::PathBuf;

    /// A scratch repo under the system temp dir, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str, files: &[(&str, &str)]) -> Scratch {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "yonk-coverage-{name}-{}-{nanos}",
                std::process::id()
            ));
            for (path, text) in files {
                let p = dir.join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            Scratch(dir)
        }

        fn map(&self) -> TestMap {
            TestMap::build(&self.0, None).expect("scratch repo builds")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn paths(sel: &Selection) -> Vec<&str> {
        sel.tests.iter().map(|t| t.path.as_str()).collect()
    }

    // ---- Python: `importlib.import_module` with a computed name ----------

    const PY_REPO: &[(&str, &str)] = &[
        ("app/__init__.py", ""),
        ("app/plugins/__init__.py", ""),
        (
            "app/plugins/greet.py",
            // Lines: 1 decorator import, 4 def hello, 5 body, 8 def bye, 9 body.
            "import functools\n\n\ndef hello(name):\n    return f\"hi {name}\"\n\n\ndef bye(name):\n    return f\"bye {name}\"\n",
        ),
        (
            "app/loader.py",
            "import importlib\n\n\ndef load(name):\n    return importlib.import_module(\"app.plugins.\" + name)\n",
        ),
        (
            "tests/test_plugins.py",
            "from app.loader import load\n\n\ndef test_hello():\n    assert load(\"greet\").hello(\"x\") == \"hi x\"\n",
        ),
        (
            "tests/test_other.py",
            "def test_nothing():\n    assert True\n",
        ),
    ];

    /// `coverage json --show-contexts` output for a pytest-cov run with
    /// `--cov-context=test`. Import-time lines (the `def`s) run in the
    /// empty context or in the test that triggered the import.
    const PY_COVERAGE_JSON: &str = r#"{
      "meta": {"version": "7.4.0", "show_contexts": true},
      "files": {
        "app/plugins/greet.py": {
          "executed_lines": [1, 4, 5, 8],
          "contexts": {
            "1": ["tests/test_plugins.py::test_hello|run"],
            "4": ["tests/test_plugins.py::test_hello|run"],
            "5": ["tests/test_plugins.py::test_hello|run"],
            "8": ["tests/test_plugins.py::test_hello|run"]
          }
        },
        "app/loader.py": {
          "executed_lines": [1, 4, 5],
          "contexts": {"1": [""], "4": [""], "5": ["tests/test_plugins.py::test_hello|run"]}
        },
        "tests/test_other.py": {
          "executed_lines": [1, 2],
          "contexts": {"1": [""], "2": ["tests.test_other.test_nothing|run"]}
        }
      }
    }"#;

    #[test]
    fn python_dynamic_import_is_found_only_with_coverage() {
        let repo = Scratch::new("py", PY_REPO);
        let map = repo.map();
        let records = parse_coverage_py(PY_COVERAGE_JSON).unwrap();
        let mut cov = CoverageMap::new();
        cov.add(&map, &repo.0, &records, None);
        assert_eq!(cov.unresolved_tests().collect::<Vec<_>>(), [""]);
        assert_eq!(cov.unresolved_files().count(), 0);

        let hello = [ChangedEntity::entity("app/plugins/greet.py", "hello")];
        // The static map can't follow `import_module("app.plugins." + name)`.
        assert!(map.affected(&hello).tests.is_empty());
        let sel = map.affected_with_coverage(&hello, &cov);
        assert_eq!(paths(&sel), ["tests/test_plugins.py"]);
        assert_eq!(sel.tests[0].framework, Framework::Pytest);

        // `bye`'s `def` line ran at import, its body never: not selected.
        let bye = [ChangedEntity::entity("app/plugins/greet.py", "bye")];
        assert!(map.affected_with_coverage(&bye, &cov).tests.is_empty());

        // Top-level code: every test that ran any line of the file.
        let file = [ChangedEntity::file("app/plugins/greet.py")];
        assert_eq!(
            paths(&map.affected_with_coverage(&file, &cov)),
            ["tests/test_plugins.py"]
        );
        // A deleted (unknown) entity widens to the whole file.
        let gone = [ChangedEntity::entity("app/plugins/greet.py", "gone")];
        assert_eq!(
            paths(&map.affected_with_coverage(&gone, &cov)),
            ["tests/test_plugins.py"]
        );
        // The static selection is kept: `load` reaches the test statically.
        let load = [ChangedEntity::entity("app/loader.py", "load")];
        assert_eq!(
            paths(&map.affected_with_coverage(&load, &cov)),
            ["tests/test_plugins.py"]
        );
    }

    #[test]
    fn coverage_py_parses_contexts_and_plain_reports() {
        let records = parse_coverage_py(PY_COVERAGE_JSON).unwrap();
        let other: Vec<_> = records
            .iter()
            .filter(|r| r.file == "tests/test_other.py")
            .map(|r| (r.test.as_deref(), r.lines.clone()))
            .collect();
        assert_eq!(
            other,
            [
                (None, vec![(1, 1)]),
                (Some("tests.test_other.test_nothing"), vec![(2, 2)])
            ]
        );
        let greet = records
            .iter()
            .find(|r| r.file == "app/plugins/greet.py")
            .unwrap();
        assert_eq!(greet.lines, [(1, 1), (4, 5), (8, 8)]);

        let plain = parse_coverage_py(
            r#"{"files": {"a.py": {"executed_lines": [3, 1, 2, 7], "missing_lines": [5]}}}"#,
        )
        .unwrap();
        assert_eq!(
            plain,
            [CoverageRecord {
                test: None,
                file: "a.py".into(),
                lines: vec![(1, 3), (7, 7)],
            }]
        );
        for bad in [
            "not json",
            "{}",
            r#"{"files": {"a.py": {}}}"#,
            r#"{"files": {"a.py": {"executed_lines": ["x"]}}}"#,
            r#"{"files": {"a.py": {"contexts": {"x": [""]}}}}"#,
            r#"{"files": {"a.py": {"contexts": {"1": [3]}}}}"#,
        ] {
            assert!(parse_coverage_py(bad).is_err(), "{bad}");
        }
    }

    /// `coverage xml` for the same run as [`PY_COVERAGE_JSON`], restricted
    /// to `tests/test_plugins.py` (`pytest tests/test_plugins.py --cov`).
    const PY_COVERAGE_XML: &str = r#"<?xml version="1.0" ?>
<!DOCTYPE coverage SYSTEM "https://raw.githubusercontent.com/cobertura/web/master/htdocs/xml/coverage-04.dtd">
<coverage version="7.4.0" timestamp="1700000000000" lines-valid="9" lines-covered="7" line-rate="0.78" branches-covered="0" branches-valid="0" branch-rate="0" complexity="0">
	<!-- Generated by coverage.py: https://coverage.readthedocs.io/en/7.4.0 -->
	<sources>
		<source>/ci/checkout</source>
	</sources>
	<packages>
		<package name="app.plugins" line-rate="0.8" branch-rate="0" complexity="0">
			<classes>
				<class name="greet.py" filename="app/plugins/greet.py" complexity="0" line-rate="0.8" branch-rate="0">
					<methods/>
					<lines>
						<line number="1" hits="1"/>
						<line number="4" hits="1"/>
						<line number="5" hits="1"/>
						<line number="8" hits="1"/>
						<line number="9" hits="0"/>
					</lines>
				</class>
			</classes>
		</package>
		<package name="app" line-rate="1" branch-rate="0" complexity="0">
			<classes>
				<class name="loader.py" filename="app/loader.py" complexity="0" line-rate="1" branch-rate="0">
					<methods/>
					<lines>
						<line number="1" hits="1"/>
						<line number="4" hits="1"/>
						<line number="5" hits="1"/>
					</lines>
				</class>
			</classes>
		</package>
	</packages>
</coverage>
"#;

    /// yonk-u3nt: a coverage.py XML report finds the same dynamic-import
    /// test as the JSON one, with the test run passed as `default_test`.
    #[test]
    fn python_dynamic_import_is_found_with_cobertura_xml() {
        let repo = Scratch::new("pyxml", PY_REPO);
        let map = repo.map();
        let records = parse_cobertura(PY_COVERAGE_XML).unwrap();
        // Relative names are joined to the one `<source>`; the resolver
        // matches them by suffix (the report came from another checkout).
        assert_eq!(records[0].file, "/ci/checkout/app/plugins/greet.py");
        assert_eq!(records[0].lines, [(1, 1), (4, 5), (8, 8)]);
        let mut cov = CoverageMap::new();
        cov.add(&map, &repo.0, &records, Some("tests/test_plugins.py"));
        assert_eq!(cov.unresolved_tests().count(), 0);
        assert_eq!(cov.unresolved_files().count(), 0);

        let hello = [ChangedEntity::entity("app/plugins/greet.py", "hello")];
        assert!(map.affected(&hello).tests.is_empty());
        let sel = map.affected_with_coverage(&hello, &cov);
        assert_eq!(paths(&sel), ["tests/test_plugins.py"]);
        // `bye`'s body (line 9) has hits="0": not selected.
        let bye = [ChangedEntity::entity("app/plugins/greet.py", "bye")];
        assert!(map.affected_with_coverage(&bye, &cov).tests.is_empty());

        // With no test to attribute the run to, nothing is attributed.
        let mut none = CoverageMap::new();
        none.add(&map, &repo.0, &records, None);
        assert!(map.affected_with_coverage(&hello, &none).tests.is_empty());
    }

    #[test]
    fn cobertura_parses_reports_and_rejects_garbage() {
        // No sources, a file split over two classes, lines under <methods>
        // (Istanbul), entities in names, an absolute name, a CDATA section,
        // single quotes, a `>` inside an attribute value.
        let xml = r#"<coverage><packages><package name="p"><classes>
<class name="A" filename="src/a&amp;b.ts"><methods><method name="f" signature='x>y'><lines>
<line number="3" hits="2"/></lines></method></methods><lines><line number="3" hits="2"/><line number="4" hits="0"/><line number="1" hits="1" branch="true" condition-coverage="50% (1/2)"/></lines></class>
<class name="B" filename="lib/b.go"><lines><line number="7" hits="1"/></lines></class>
<class name="A2" filename="src/a&amp;b.ts"><lines><line number="5" hits="1.0"/></lines></class>
<class name="C" filename="/abs/c.py"/>
<![CDATA[ <line number="99" hits="1"/> ]]>
</classes></package></packages></coverage>"#;
        let got: Vec<_> = parse_cobertura(xml)
            .unwrap()
            .into_iter()
            .map(|r| (r.test, r.file, r.lines))
            .collect();
        assert_eq!(
            got,
            [
                (None, "src/a&b.ts".to_string(), vec![(1, 1), (3, 3), (5, 5)]),
                (None, "lib/b.go".to_string(), vec![(7, 7)]),
                (None, "/abs/c.py".to_string(), vec![]),
            ]
        );
        // One source: relative names joined, absolute ones kept; `.` and
        // several sources leave names as written.
        let with = |sources: &str| {
            parse_cobertura(&format!(
                "<coverage><sources>{sources}</sources><packages><package><classes>\
                 <class filename=\"a.py\"><lines><line number=\"1\" hits=\"1\"/></lines></class>\
                 <class filename=\"/x/b.py\"/></classes></package></packages></coverage>"
            ))
            .unwrap()
            .into_iter()
            .map(|r| r.file)
            .collect::<Vec<_>>()
        };
        assert_eq!(with("<source>/r/src/</source>"), ["/r/src/a.py", "/x/b.py"]);
        assert_eq!(with("<source>C:\\r</source>"), ["C:\\r/a.py", "/x/b.py"]);
        assert_eq!(with("<source>.</source>"), ["a.py", "/x/b.py"]);
        assert_eq!(with(""), ["a.py", "/x/b.py"]);
        assert_eq!(
            with("<source>/a</source><source>/b</source>"),
            ["a.py", "/x/b.py"]
        );
        assert!(parse_cobertura("<coverage/>").unwrap().is_empty());
        for bad in [
            "",
            "not xml",
            "<report/>",
            "<coverage><line number=\"1\" hits=\"1\"/></coverage>",
            "<coverage><class><lines/></class></coverage>",
            "<coverage><class filename=\"\"/></coverage>",
            "<coverage><class filename=\"a&bogus;\"/></coverage>",
            "<coverage><class filename=\"a\"><line number=\"x\" hits=\"1\"/></class></coverage>",
            "<coverage><class filename=\"a\"><line number=\"1\"/></class></coverage>",
            "<coverage><class filename=\"a\"><line number=\"-1\" hits=\"1\"/></class></coverage>",
            "<coverage><!-- open",
            "<coverage><class filename=\"a",
            "<coverage></>",
            "<>",
        ] {
            assert!(parse_cobertura(bad).is_err(), "{bad}");
        }
        // The error names the line.
        let err = parse_cobertura("<coverage>\n<class filename=\"a\">\n<line hits=\"1\"/>")
            .unwrap_err()
            .to_string();
        assert_eq!(err, "cobertura line 3: bad line number");
    }

    #[test]
    fn xml_unescape_table() {
        let cases: &[(&str, Option<&str>)] = &[
            ("plain", Some("plain")),
            ("a&amp;b&lt;c&gt;d&quot;e&apos;f", Some("a&b<c>d\"e'f")),
            ("&#65;&#x42;&#X43;", Some("ABC")),
            ("&#xD800;", None),
            ("&nope;", None),
            ("&amp", None),
            ("&#;", None),
        ];
        for (input, want) in cases {
            assert_eq!(unescape(input).as_deref(), *want, "{input}");
        }
    }

    #[test]
    fn python_dotted_context_resolves_to_the_test_module() {
        let repo = Scratch::new("pydot", PY_REPO);
        let map = repo.map();
        let resolver = Resolver::new(&map, &repo.0);
        let id = |s: &str| -> Vec<&str> {
            resolver
                .tests(s)
                .into_iter()
                .map(|i| map.files[i as usize].path.as_str())
                .collect()
        };
        assert_eq!(id("tests.test_other.test_nothing"), ["tests/test_other.py"]);
        assert_eq!(
            id("tests/test_other.py::test_nothing"),
            ["tests/test_other.py"]
        );
        assert_eq!(id("tests_test_other_py"), ["tests/test_other.py"]);
        assert_eq!(
            id("tests"),
            ["tests/test_other.py", "tests/test_plugins.py"]
        );
        assert!(id("app/loader.py").is_empty(), "not a test file");
        assert!(id("nope.nothing").is_empty());
    }

    // ---- TypeScript: `import()` with a template specifier, via lcov ------

    const TS_REPO: &[(&str, &str)] = &[
        (
            "src/plugins/hello.ts",
            "export function hello(): string {\n  return \"hi\";\n}\n\nexport function bye(): string {\n  return \"bye\";\n}\n",
        ),
        (
            "src/loader.ts",
            "export async function load(name: string) {\n  return import(`./plugins/${name}`);\n}\n",
        ),
        (
            "tests/plugins.test.ts",
            "import { load } from \"../src/loader\";\n\ntest(\"hello\", async () => {\n  expect((await load(\"hello\")).hello()).toBe(\"hi\");\n});\n",
        ),
        ("tests/other.test.ts", "test(\"x\", () => {});\n"),
        ("package.json", "{\"devDependencies\": {\"vitest\": \"1\"}}\n"),
    ];

    /// An lcov tracefile merged from per-test-file runs: absolute paths from
    /// the CI checkout and geninfo-sanitized `TN:` names.
    const TS_LCOV: &str = "\
TN:tests_plugins_test_ts
SF:/ci/work/repo/src/plugins/hello.ts
FN:1,hello
FN:5,bye
FNDA:1,hello
FNDA:0,bye
DA:2,1
DA:6,0
LF:2
LH:1
end_of_record
TN:tests_plugins_test_ts
SF:/ci/work/repo/src/loader.ts
DA:2,1
end_of_record
TN:other_unknown_test
SF:/ci/work/repo/src/plugins/hello.ts
DA:6,4
end_of_record
";

    #[test]
    fn typescript_dynamic_import_is_found_only_with_coverage() {
        let repo = Scratch::new("ts", TS_REPO);
        let map = repo.map();
        let records = parse_lcov(TS_LCOV).unwrap();
        let mut cov = CoverageMap::new();
        cov.add(&map, &repo.0, &records, None);
        assert_eq!(
            cov.unresolved_tests().collect::<Vec<_>>(),
            ["other_unknown_test"]
        );

        let hello = [ChangedEntity::entity("src/plugins/hello.ts", "hello")];
        assert!(map.affected(&hello).tests.is_empty());
        let sel = map.affected_with_coverage(&hello, &cov);
        assert_eq!(paths(&sel), ["tests/plugins.test.ts"]);
        assert_eq!(sel.tests[0].framework, Framework::Vitest);

        let bye = [ChangedEntity::entity("src/plugins/hello.ts", "bye")];
        assert!(map.affected_with_coverage(&bye, &cov).tests.is_empty());
    }

    #[test]
    fn lcov_parses_records_and_rejects_garbage() {
        let records = parse_lcov(TS_LCOV).unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(
            records[0],
            CoverageRecord {
                test: Some("tests_plugins_test_ts".into()),
                file: "/ci/work/repo/src/plugins/hello.ts".into(),
                lines: vec![(2, 2)],
            }
        );
        // No TN, checksums, CRLF, a missing end_of_record.
        let plain = parse_lcov("SF:a.js\r\nDA:3,1,abc\r\nDA:1,2\r\nDA:2,1\r\nDA:9,0\r\n").unwrap();
        assert_eq!(
            plain,
            [CoverageRecord {
                test: None,
                file: "a.js".into(),
                lines: vec![(1, 3)],
            }]
        );
        for bad in ["DA:1,1\n", "SF:a.js\nDA:x,1\n", "SF:a.js\nDA:1\n", "SF:\n"] {
            assert!(parse_lcov(bad).is_err(), "{bad:?}");
        }
        assert!(parse_lcov("").unwrap().is_empty());
    }

    // ---- Go: a registry filled from a package variable --------------------
    // (The static map follows the registration, but not the program the
    // test runs in a child process.)

    const GO_REPO: &[(&str, &str)] = &[
        ("go.mod", "module example.com/m\n\ngo 1.22\n"),
        (
            "registry/registry.go",
            "package registry\n\nvar fns = map[string]func() string{}\n\nfunc Register(name string, f func() string) bool { fns[name] = f; return true }\n\nfunc Get(name string) func() string { return fns[name] }\n",
        ),
        (
            "plugins/plugins.go",
            // Lines: 5 Hello, 6 body, 9 Bye, 10 body, 13 the registration.
            "package plugins\n\nimport \"example.com/m/registry\"\n\nfunc Hello() string {\n\treturn \"hi\"\n}\n\nfunc Bye() string {\n\treturn \"bye\"\n}\n\nvar Registered = registry.Register(\"hello\", Hello)\n",
        ),
        (
            "app/app_test.go",
            "package app\n\nimport (\n\t\"os/exec\"\n\t\"testing\"\n)\n\nfunc TestHello(t *testing.T) {\n\tout, err := exec.Command(\"go\", \"run\", \"../cmd/hello\").Output()\n\tif err != nil || string(out) != \"hi\" {\n\t\tt.Fatal(\"hello\")\n\t}\n}\n",
        ),
        (
            "cmd/hello/main.go",
            "package main\n\nimport (\n\t\"fmt\"\n\n\t_ \"example.com/m/plugins\"\n\t\"example.com/m/registry\"\n)\n\nfunc main() {\n\tfmt.Print(registry.Get(\"hello\")())\n}\n",
        ),
    ];

    /// Coverage of the program package `app`'s test runs, as
    /// `go tool covdata textfmt` prints it.
    const GO_PROFILE: &str = "\
mode: set
example.com/m/plugins/plugins.go:5.20,7.2 1 1
example.com/m/plugins/plugins.go:9.18,11.2 1 0
example.com/m/plugins/plugins.go:13.13,13.54 1 1
example.com/m/registry/registry.go:5.48,5.64 1 1
example.com/m/registry/registry.go:7.38,7.58 1 1
";

    #[test]
    fn go_registry_dependency_is_found_only_with_coverage() {
        let repo = Scratch::new("go", GO_REPO);
        let map = repo.map();
        let records = parse_go_cover(GO_PROFILE).unwrap();
        let mut cov = CoverageMap::new();
        // The profile names no test: attribute it to the test package.
        cov.add(&map, &repo.0, &records, Some("example.com/m/app"));
        assert_eq!(cov.unresolved_tests().count(), 0);
        assert_eq!(cov.unresolved_files().count(), 0);

        let hello = [ChangedEntity::entity("plugins/plugins.go", "Hello")];
        assert!(map.affected(&hello).tests.is_empty());
        let sel = map.affected_with_coverage(&hello, &cov);
        assert_eq!(paths(&sel), ["app/app_test.go"]);
        assert_eq!(sel.tests[0].framework, Framework::GoTest);

        let bye = [ChangedEntity::entity("plugins/plugins.go", "Bye")];
        assert!(map.affected_with_coverage(&bye, &cov).tests.is_empty());

        // Without a test id the records can't be attributed.
        let mut none = CoverageMap::new();
        none.add(&map, &repo.0, &records, None);
        assert!(map.affected_with_coverage(&hello, &none).tests.is_empty());
        assert_eq!(none.unresolved_tests().collect::<Vec<_>>(), [""]);
    }

    #[test]
    fn go_cover_parses_blocks_and_rejects_garbage() {
        let records = parse_go_cover(GO_PROFILE).unwrap();
        assert_eq!(
            records[0],
            CoverageRecord {
                test: None,
                file: "example.com/m/plugins/plugins.go".into(),
                lines: vec![(5, 7), (13, 13)],
            }
        );
        assert_eq!(records[1].lines, [(5, 5), (7, 7)]);
        // Concatenated profiles; a huge block is a range, not 4e9 lines.
        let two = parse_go_cover(
            "mode: count\na.go:1.1,4000000000.2 3 2\nmode: count\na.go:2.1,3.1 1 0\n",
        )
        .unwrap();
        assert_eq!(two.len(), 1);
        assert_eq!(two[0].lines, [(1, 4_000_000_000)]);
        for bad in [
            "a.go:1.1,2.1 1\n",
            "a.go 1 1\n",
            "a.go:1.1-2.1 1 1\n",
            "a.go:x.1,2.1 1 1\n",
            "a.go:3.1,2.1 1 1\n",
            "a.go:1.1,2.1 1 -1\n",
            "a.go:1.1,2.1 x 1\n",
            // `x:1,2 y/b.go:5.1,6.1 3 0` cut before its count: not file `x`.
            "x:1,2 y/b.go:5.1,6.1 3",
        ] {
            assert!(parse_go_cover(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn ranges_merge_and_overlap() {
        assert_eq!(
            normalize_ranges(vec![(5, 6), (0, 0), (1, 2), (3, 3), (9, 8), (6, 7)]),
            [(1, 3), (5, 7)]
        );
        let r = [(1, 3), (5, 7)];
        assert!(overlaps(&r, 3, 4));
        assert!(!overlaps(&r, 4, 4));
        assert!(overlaps(&r, 4, 5));
        assert!(!overlaps(&r, 8, 100));
        assert!(!overlaps(&[], 1, 1));
    }
}
