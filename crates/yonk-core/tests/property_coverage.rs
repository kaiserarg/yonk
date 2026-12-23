//! Coverage reports read the same in every format, and coverage only ever
//! adds tests. One model of files and covered lines is written as LCOV,
//! coverage.py JSON (with and without contexts), Cobertura and a Go profile.
//! Each parser must give the model back, and a damaged report must be an
//! error or a subset of the model: an invented line hides a broken report.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::verify::coverage::{
    parse_cobertura, parse_coverage_py, parse_go_cover, parse_lcov, CoverageError, CoverageMap,
    CoverageRecord,
};
use yonk_core::verify::{ChangedEntity, TestFile, TestMap};

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("yonk-prop-coverage-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}

impl Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// How often each interesting case came up (per format, or `""`), so no test
/// passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<(&'static str, &'static str), usize>>);

impl Counts {
    fn hit(&self, name: &'static str, format: &'static str) {
        *self.0.borrow_mut().entry((name, format)).or_default() += 1;
    }

    fn at_least(&self, floor: usize, name: &'static str, formats: &[&'static str]) {
        let counts = self.0.borrow();
        for format in formats {
            let n = counts.get(&(name, *format)).copied().unwrap_or(0);
            assert!(n >= floor, "{name} {format}: {n} < {floor} in {counts:?}");
        }
    }
}

// ---- The model ------------------------------------------------------------

/// What one run executed in one file.
#[derive(Debug, Clone)]
struct Rec {
    test: Option<String>,
    path: String,
    /// `(first line, lines after it, hit count)`.
    blocks: Vec<(u32, u32, u32)>,
}

impl Rec {
    /// Every `(line, count)`; a line may repeat.
    fn hits(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.blocks
            .iter()
            .flat_map(|&(a, len, n)| (a..=a.saturating_add(len)).map(move |line| (line, n)))
    }
}

/// How to write the report.
#[derive(Debug, Clone)]
struct Style {
    checksum: bool,
    noise: bool,
    end_of_record: bool,
    sources: usize,
}

type Key = (Option<String>, String);
type Lines = BTreeMap<Key, BTreeSet<u32>>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Format {
    Lcov,
    PyContexts,
    PyPlain,
    Cobertura,
    Go,
}

const FORMATS: [Format; 5] = [
    Format::Lcov,
    Format::PyContexts,
    Format::PyPlain,
    Format::Cobertura,
    Format::Go,
];
const NAMES: [&str; 5] = ["lcov", "py contexts", "py plain", "cobertura", "go"];
const SOURCES: [&str; 2] = ["/ci/checkout", "/ci/other"];

impl Format {
    fn name(self) -> &'static str {
        NAMES[self as usize]
    }

    fn parse(self, text: &str) -> Result<Vec<CoverageRecord>, CoverageError> {
        match self {
            Format::Lcov => parse_lcov(text),
            Format::PyContexts | Format::PyPlain => parse_coverage_py(text),
            Format::Cobertura => parse_cobertura(text),
            Format::Go => parse_go_cover(text),
        }
    }

    fn write(self, model: &[Rec], style: &Style, crlf: bool) -> String {
        let text = match self {
            Format::Lcov => lcov(model, style),
            Format::PyContexts => coverage_py(model, true),
            Format::PyPlain => coverage_py(model, false),
            Format::Cobertura => cobertura(model, style),
            Format::Go => go_cover(model),
        };
        if crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        }
    }

    /// The test and file a record of `rec` is read back as.
    fn key(self, rec: &Rec, style: &Style) -> Key {
        let test = match self {
            Format::Lcov | Format::PyContexts => rec.test.clone(),
            _ => None,
        };
        let absolute = rec.path.starts_with(['/', '\\']) || rec.path.starts_with("C:");
        let path = if self == Format::Cobertura && style.sources == 1 && !absolute {
            format!("{}/{}", SOURCES[0], rec.path)
        } else {
            rec.path.clone()
        };
        (test, path)
    }

    /// The model's lines with a positive count.
    fn expected(self, model: &[Rec], style: &Style) -> Lines {
        let mut out = Lines::new();
        for rec in model {
            for (line, n) in rec.hits() {
                if n > 0 {
                    out.entry(self.key(rec, style)).or_default().insert(line);
                }
            }
        }
        out
    }
}

// ---- Writers: one tag or record per line ----------------------------------

fn lcov(model: &[Rec], style: &Style) -> String {
    let mut s = String::new();
    for rec in model {
        s += &format!(
            "TN:{}\nSF:{}\n",
            rec.test.as_deref().unwrap_or(""),
            rec.path
        );
        if style.noise {
            s += "FN:3,f\nFNDA:1,f\nBRDA:3,0,0,1\n";
        }
        for (line, n) in rec.hits() {
            let sum = if style.checksum { ",1B2M2Y8A" } else { "" };
            s += &format!("DA:{line},{n}{sum}\n");
        }
        if style.noise {
            s += "LF:99\nLH:98\n";
        }
        if style.end_of_record {
            s += "end_of_record\n";
        }
    }
    s
}

fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn coverage_py(model: &[Rec], contexts: bool) -> String {
    // One entry per path: a repeated JSON key would lose data.
    let mut files: BTreeMap<&str, BTreeMap<u32, BTreeSet<String>>> = BTreeMap::new();
    for rec in model {
        let file = files.entry(&rec.path).or_default();
        for (line, n) in rec.hits() {
            let ctxs = file.entry(line).or_default();
            if n > 0 {
                match &rec.test {
                    Some(t) => ctxs.extend([format!("{t}|run"), format!("{t}|setup")]),
                    None => drop(ctxs.insert(String::new())),
                }
            }
        }
    }
    let files: Vec<_> = files
        .into_iter()
        .map(|(path, lines)| {
            let numbers = |hit: bool| {
                let of = lines.iter().filter(|(_, c)| c.is_empty() != hit);
                of.map(|(l, _)| l.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let mut s = format!(
                "{}: {{\n\"executed_lines\": [{}],\n\"missing_lines\": [{}]",
                quoted(path),
                numbers(true),
                numbers(false)
            );
            if contexts {
                let rows: Vec<_> = lines
                    .iter()
                    .filter(|(_, c)| !c.is_empty())
                    .map(|(l, c)| {
                        let c: Vec<_> = c.iter().map(|c| quoted(c)).collect();
                        format!("\"{l}\": [{}]", c.join(", "))
                    })
                    .collect();
                s += &format!(",\n\"contexts\": {{\n{}\n}}", rows.join(",\n"));
            }
            s + "\n}"
        })
        .collect();
    format!(
        "{{\n\"meta\": {{\"show_contexts\": {contexts}}},\n\"files\": {{\n{}\n}}\n}}\n",
        files.join(",\n")
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn cobertura(model: &[Rec], style: &Style) -> String {
    let mut s = String::from("<?xml version=\"1.0\" ?>\n<coverage version=\"7\">\n<sources>\n");
    for source in &SOURCES[..style.sources] {
        s += &format!("<source>{source}</source>\n");
    }
    s += "</sources>\n<packages>\n<package name=\"p\">\n<classes>\n";
    for rec in model {
        let path = xml_escape(&rec.path);
        s += &format!("<class name=\"c\" filename=\"{path}\">\n");
        if style.noise {
            s += "<!-- <line number=\"77\" hits=\"1\"/> -->\n<methods/>\n";
        }
        s += "<lines>\n";
        for (line, n) in rec.hits() {
            s += &format!("<line number=\"{line}\" hits=\"{n}\"/>\n");
        }
        s += "</lines>\n</class>\n";
    }
    s + "</classes>\n</package>\n</packages>\n</coverage>\n"
}

fn go_cover(model: &[Rec]) -> String {
    let mut s = String::from("mode: count\n");
    for rec in model {
        for &(a, len, n) in &rec.blocks {
            let b = a.saturating_add(len);
            s += &format!("{}:{a}.1,{b}.2 1 {n}\n", rec.path);
        }
    }
    s
}

// ---- Generators -----------------------------------------------------------

/// Left out, as the formats can't carry them: whitespace around a path (LCOV
/// trims it), `|` in a test name (coverage.py's phase separator), and `:` as
/// the second byte of a relative path (it reads as a drive letter).
const PATHS: [&str; 10] = [
    "src/a.ts",
    "my dir/a.py",
    "src/é✓.ts",
    "a&b<c>\"d'.ts",
    "a,b:c.go",
    "src\\win.ts",
    "C:\\w\\a.ts",
    "/abs/c.py",
    "example.com/m/p.go",
    // Cut after its statement count, a Go line for this path has a prefix
    // that looks like a block of its own.
    "pkg:1,2 y/b.go",
];
const TESTS: [&str; 4] = [
    "tests/test_a.py::test_x",
    "tests_a_test_ts",
    "tést \"b\" & c",
    "back\\slash, 1:2",
];

fn blocks(start: impl Strategy<Value = u32>) -> impl Strategy<Value = Vec<(u32, u32, u32)>> {
    let count = prop_oneof![3 => Just(0u32), 2 => Just(1), 1 => Just(7), 1 => Just(10)];
    prop::collection::vec((start, 0u32..4, count), 0..6)
}

fn model() -> impl Strategy<Value = Vec<Rec>> {
    let start = prop_oneof![9 => 1u32..40, 1 => u32::MAX - 5..=u32::MAX];
    let rec = (
        prop::option::of(select(&TESTS[..])),
        select(&PATHS[..]),
        blocks(start),
    )
        .prop_map(|(test, path, blocks)| Rec {
            test: test.map(String::from),
            path: path.into(),
            blocks,
        });
    prop::collection::vec(rec, 1..7)
}

fn style() -> impl Strategy<Value = Style> {
    (any::<[bool; 3]>(), 0usize..3).prop_map(|([checksum, noise, end_of_record], sources)| Style {
        checksum,
        noise,
        end_of_record,
        sources,
    })
}

/// Where and with what to damage a report.
#[derive(Debug, Clone)]
struct Damage {
    at: Index,
    garbage: String,
}

/// No digit, ASCII letter or `<`: on a line of its own, such garbage can't
/// spell a record, so it must not change what the others mean.
fn damage() -> impl Strategy<Value = Damage> {
    (any::<Index>(), "[()\"\r/=>\\[,.\\]{}:|&#;é✓\\\\\t -]{0,20}")
        .prop_map(|(at, garbage)| Damage { at, garbage })
}

impl Damage {
    /// Cut anywhere, inside the last line, and just before a separator.
    fn cuts<'a>(&self, text: &'a str) -> Vec<&'a str> {
        let last = text.trim_end().rfind('\n').map_or(0, |i| i + 1);
        let all: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let tail: Vec<usize> = all.iter().copied().filter(|&i| i >= last).collect();
        let seps: Vec<usize> = text.match_indices([' ', ',', ':']).map(|m| m.0).collect();
        [all, tail, seps]
            .iter()
            .filter(|at| !at.is_empty())
            .map(|at| &text[..*self.at.get(at)])
            .collect()
    }

    fn garbage_line(&self, text: &str) -> String {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        let mut out = text.to_string();
        out.insert_str(*self.at.get(&starts), &format!("{}\n", self.garbage));
        out
    }

    fn splice(&self, text: &str) -> String {
        let mut at: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        at.push(text.len());
        let mut out = text.to_string();
        out.insert_str(*self.at.get(&at), &self.garbage);
        out
    }
}

// ---- Properties -----------------------------------------------------------

/// The lines `records` hold, or the first one `model` lacks. A wrong range
/// may be huge, so it is walked and never collected.
fn lines_within(records: &[CoverageRecord], model: &Lines) -> Result<Lines, String> {
    let mut out = Lines::new();
    for rec in records.iter().filter(|r| !r.lines.is_empty()) {
        let key = (rec.test.clone(), rec.file.clone());
        let Some(want) = model.get(&key) else {
            return Err(format!("extra record {rec:?}"));
        };
        let got = out.entry(key).or_default();
        for line in rec.lines.iter().flat_map(|&(a, b)| a..=b) {
            if !want.contains(&line) {
                return Err(format!("extra line {line} in {rec:?}"));
            }
            got.insert(line);
        }
    }
    Ok(out)
}

fn check_whole(model: &[Rec], style: &Style, counts: &Counts) -> Result<(), TestCaseError> {
    let paths: BTreeSet<_> = model.iter().map(|r| &r.path).collect();
    if paths.len() < model.len() {
        counts.hit("repeated path", "");
    }
    for format in FORMATS {
        let want = format.expected(model, style);
        let covered = |key: &Key, line| want.get(key).is_some_and(|l| l.contains(&line));
        let missed: BTreeSet<(Key, u32)> = model
            .iter()
            .flat_map(|rec| {
                rec.hits()
                    .map(|(line, n)| (format.key(rec, style), line, n))
            })
            .filter(|(_, _, n)| *n == 0)
            .map(|(key, line, _)| (key, line))
            .collect();
        let (mixed, zero): (Vec<_>, Vec<_>) = missed
            .into_iter()
            .partition(|(key, line)| covered(key, *line));
        if !zero.is_empty() {
            counts.hit("zero-hit line", format.name());
        }
        if !mixed.is_empty() {
            counts.hit("zero and positive hits", format.name());
        }
        for crlf in [false, true] {
            let text = format.write(model, style, crlf);
            let records = match format.parse(&text) {
                Ok(records) => records,
                Err(e) => return Err(TestCaseError::fail(format!("{format:?}: {e}\n{text}"))),
            };
            for rec in &records {
                prop_assert!(
                    rec.lines.iter().all(|r| r.0 > 0 && r.0 <= r.1)
                        && rec.lines.windows(2).all(|w| w[0].1 < w[1].0),
                    "{format:?}: unsorted or overlapping {rec:?}\n{text}"
                );
                for ((test, file), line) in &zero {
                    prop_assert!(
                        rec.test != *test
                            || rec.file != *file
                            || !rec.lines.iter().any(|r| r.0 <= *line && *line <= r.1),
                        "{format:?}: line {line} has no hits in {rec:?}\n{text}"
                    );
                }
            }
            let got = lines_within(&records, &want)
                .map_err(|e| TestCaseError::fail(format!("{format:?}: {e}\n{text}")))?;
            prop_assert_eq!(&got, &want, "{:?}\n{}", format, text);
            if !got.is_empty() {
                counts.hit("lines read", format.name());
                if text.contains("\r\n") {
                    counts.hit("CRLF lines read", format.name());
                }
            }
        }
    }
    Ok(())
}

fn check_damaged(
    model: &[Rec],
    style: &Style,
    damage: &Damage,
    counts: &Counts,
) -> Result<(), TestCaseError> {
    for format in FORMATS {
        let want = format.expected(model, style);
        for crlf in [false, true] {
            let text = format.write(model, style, crlf);
            for cut in damage.cuts(&text) {
                match format.parse(cut) {
                    Err(_) => counts.hit("truncated error", format.name()),
                    Ok(records) => {
                        let got = lines_within(&records, &want)
                            .map_err(|e| TestCaseError::fail(format!("{format:?}: {e}\n{cut}")))?;
                        // Losing only the last newline is no damage.
                        if !got.is_empty() && cut.len() < text.trim_end().len() {
                            counts.hit("truncated lines read", format.name());
                        }
                    }
                }
            }
            let noisy = damage.garbage_line(&text);
            if let Ok(records) = format.parse(&noisy) {
                lines_within(&records, &want)
                    .map_err(|e| TestCaseError::fail(format!("{format:?}: {e}\n{noisy}")))?;
            }
        }
    }
    Ok(())
}

/// Pieces of every format, to get garbage past the first check.
const TOKENS: [&str; 40] = [
    "<",
    ">",
    "/",
    "/>",
    "</",
    "<!--",
    "-->",
    "<![CDATA[",
    "<?",
    "<!",
    "<coverage>",
    "<source>",
    "<class filename=\"",
    "<line number=\"",
    "hits=\"",
    "=",
    "\"",
    "'",
    "&",
    "&#x",
    ";",
    "TN:",
    "SF:",
    "a.go:",
    "DA:",
    "mode:",
    "{\"files\":",
    "{",
    "}",
    "[",
    "]",
    "\"contexts\":",
    "0",
    "1",
    "4294967296",
    "-1",
    ",",
    ".",
    "é",
    "\r\n",
];

fn garbage() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        prop::collection::vec(select(&TOKENS[..]), 0..40).prop_map(|t| t.concat()),
        prop::collection::vec(
            prop_oneof![select(&TOKENS[..]), Just(" "), Just("\n")],
            0..40
        )
        .prop_map(|t| t.concat()),
    ]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn parsers_give_back_the_model(model in model(), style in style()) {
        check_whole(&model, &style, &Counts::default())?;
    }

    #[test]
    fn damaged_reports_never_add_lines(model in model(), style in style(), damage in damage()) {
        check_damaged(&model, &style, &damage, &Counts::default())?;
    }

    #[test]
    fn garbage_never_panics(model in model(), style in style(), at in any::<Index>(),
                            garbage in garbage()) {
        let damage = Damage { at, garbage: garbage.clone() };
        let mut inputs = vec![garbage];
        for written in FORMATS {
            let text = written.write(&model, &style, false);
            inputs.push(damage.splice(&text));
            inputs.push(text);
        }
        for format in FORMATS {
            for text in &inputs {
                let _ = format.parse(text);
            }
        }
    }
}

/// Runs the two parser properties again, counting what they reach.
#[test]
fn generator_reaches_the_parsers() {
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&(model(), style(), damage()), |(model, style, damage)| {
            check_whole(&model, &style, &counts)?;
            check_damaged(&model, &style, &damage, &counts)
        })
        .unwrap();
    counts.at_least(20, "repeated path", &[""]);
    for name in [
        "lines read",
        "CRLF lines read",
        "zero-hit line",
        "zero and positive hits",
        "truncated error",
    ] {
        counts.at_least(20, name, &NAMES);
    }
    // JSON cut before its last `}` is never valid, so coverage.py has no such case.
    counts.at_least(20, "truncated lines read", &["lcov", "cobertura", "go"]);
}

// ---- Selection ------------------------------------------------------------

/// `load` imports a plugin by a computed name, which only coverage can see;
/// `tests/test_util.py` imports `app/util.py` statically.
const REPO: [(&str, &str); 8] = [
    ("app/__init__.py", ""),
    ("app/plugins/__init__.py", ""),
    (
        "app/plugins/greet.py",
        "import functools\n\n\ndef hello(name):\n    return f\"hi {name}\"\n\n\ndef bye(name):\n    return f\"bye {name}\"\n",
    ),
    (
        "app/loader.py",
        "import importlib\n\n\ndef load(name):\n    return importlib.import_module(\"app.plugins.\" + name)\n",
    ),
    ("app/util.py", "LIMIT = 3\n\n\ndef helper(x):\n    return x + LIMIT\n"),
    (
        "tests/test_plugins.py",
        "from app.loader import load\n\n\ndef test_hello():\n    assert load(\"greet\").hello(\"x\") == \"hi x\"\n",
    ),
    ("tests/test_other.py", "def test_nothing():\n    assert True\n"),
    (
        "tests/test_util.py",
        "from app.util import helper\n\n\ndef test_helper():\n    assert helper(1) == 4\n",
    ),
];
const SOURCE_FILES: [&str; 6] = [
    "app/plugins/greet.py",
    "app/loader.py",
    "app/util.py",
    "app/__init__.py",
    "tests/test_other.py",
    "app/unknown.py",
];
const ENTITIES: [&str; 6] = ["hello", "bye", "load", "helper", "LIMIT", "gone"];
/// Ids that name a test of [`REPO`], and ids that name none.
const TEST_IDS: [&str; 5] = [
    "tests/test_plugins.py::test_hello",
    "tests/test_util.py",
    "tests.test_other.test_nothing",
    "tests_test_plugins_py",
    "tests",
];
const ODD_IDS: [&str; 5] = ["app/loader.py", "nope.nothing", "", "/", "::"];

fn test_id() -> impl Strategy<Value = Option<&'static str>> {
    prop_oneof![
        6 => select(&TEST_IDS[..]).prop_map(Some),
        1 => select(&ODD_IDS[..]).prop_map(Some),
        1 => Just(None),
    ]
}

/// Mostly the plugin, which no test reaches statically.
fn source_file() -> impl Strategy<Value = &'static str> {
    prop_oneof![1 => Just(SOURCE_FILES[0]), 1 => select(&SOURCE_FILES[..])]
}

fn change() -> impl Strategy<Value = ChangedEntity> {
    (source_file(), select(&ENTITIES[..]), 0u8..3).prop_map(|(path, name, kind)| match kind {
        0 => ChangedEntity::file(path),
        1 => ChangedEntity::entity(path, name),
        _ => ChangedEntity::removed_plain_def(path, name),
    })
}

#[test]
fn coverage_only_adds_tests() {
    let repo = Dir::new();
    for (path, text) in REPO {
        let path = repo.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let map = TestMap::build(&repo, None).unwrap();
    let bases = vec![
        String::new(),
        format!("{}/", repo.display()),
        "/ci/checkout/".to_string(),
    ];
    let rec = (test_id(), select(bases), source_file(), blocks(1u32..12)).prop_map(
        |(test, base, file, blocks)| Rec {
            test: test.map(String::from),
            path: base + file,
            blocks,
        },
    );
    let input = (
        prop::collection::vec(rec, 0..6),
        style(),
        test_id(),
        prop::collection::vec(change(), 0..4),
    );
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&input, |(model, style, default_test, changes)| {
            let fixed = map.affected(&changes);
            prop_assert_eq!(
                &map.affected_with_coverage(&changes, &CoverageMap::new()),
                &fixed
            );
            if !fixed.tests.is_empty() {
                counts.hit("static selection", "");
            }
            let before: BTreeSet<&TestFile> = fixed.tests.iter().collect();
            for format in FORMATS {
                let text = format.write(&model, &style, false);
                let records = format
                    .parse(&text)
                    .map_err(|e| TestCaseError::fail(format!("{format:?}: {e}\n{text}")))?;
                let mut coverage = CoverageMap::new();
                coverage.add(&map, &repo, &records, default_test);
                let sel = map.affected_with_coverage(&changes, &coverage);
                let after: BTreeSet<&TestFile> = sel.tests.iter().collect();
                prop_assert!(
                    before.is_subset(&after),
                    "{format:?} dropped a test: {fixed:?} -> {sel:?}\n{text}"
                );
                prop_assert_eq!(&sel.unmapped, &fixed.unmapped);
                prop_assert!(
                    sel.tests.windows(2).all(|w| w[0] < w[1]),
                    "unsorted or repeated: {sel:?}"
                );
                if after.len() > before.len() {
                    counts.hit("added by coverage", format.name());
                }
            }
            Ok(())
        })
        .unwrap();
    counts.at_least(20, "static selection", &[""]);
    counts.at_least(20, "added by coverage", &NAMES);
}
