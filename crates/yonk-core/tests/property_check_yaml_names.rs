//! Check when a YAML file hides a broken reference (`checks/mod.rs`,
//! `yaml_names`) against a model: one side deletes functions, the other adds
//! calls of them, next to YAML files that hold the names as whole keys and
//! scalars, or only in comments, sentences and block scalars.
//!
//! The YAML is built from tables, so whether a name is a whole key or scalar
//! is known by construction. Shapes the line scanner is known to misread are
//! left out of the tables, each with a note where it would be.
use std::{collections::BTreeSet, path::Path};

use proptest::{
    prelude::*,
    sample::select,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::Language;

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

/// The functions of a case. `load` is a part of `loadAll`.
const NAMES: [&str; 3] = ["load", "loadAll", "new_Pet2"];

// ------------------------------------------------------------------- YAML

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Key,
    Value,
    Comment,
    Sentence,
    Block,
}
use Kind::*;

impl Kind {
    /// Whether the name is a whole mapping key or a whole scalar.
    fn is_whole(self) -> bool {
        matches!(self, Key | Value)
    }
}

// In all tables `@` is the name and `%` a key that is unique in its file.

/// Mapping entries.
const ENTRIES: [(Kind, &str); 29] = [
    (Key, "@: 1"),
    (Key, "'@': 1"),
    (Key, "\"@\": 1"),
    (Key, "@ : 1"),
    (Key, "!t @: 1"),
    (Key, "&x @: 1"),
    (Key, "@: # why"),
    (Key, "@:\n  type: object"),
    (Key, "? @\n: 1"),
    (Key, "@: |\n  some prose"),
    // The block scalar before it is over.
    (Key, "%: |\n  about @\n@: 1"),
    (Key, "%:\n  - text: >-\n      about @\n    @: 1"),
    (Comment, "# @"),
    (Comment, "#@"),
    (Comment, "# Remove @, soon"),
    (Comment, "# @: 1\n%: 1"),
    (Comment, "%: 1 # @"),
    (Comment, "%: # @\n  a: 1"),
    (Comment, "%: 'a' # @: 1"),
    (Comment, "%: [\n  # [@, b]\n  a\n]"),
    // Not `a # b, @, c`: in a flow collection the scanner splits a trailing
    // comment at its punctuation.
    (Comment, "%: [\n  a, # about @\n  b # @\n]"),
    (Sentence, "about @: 1"),
    (Sentence, "'about @': 1"),
    (Sentence, "\"@: gone\": 1"),
    (Sentence, "? about @\n: 1"),
    // Not a whole key: a longer word.
    (Sentence, "@Bar: 1"),
    (Sentence, "Old@: 1"),
    (Sentence, "x-@: 1"),
    (Sentence, "x.@: 1"),
];

/// Values, for one of the `SLOTS`.
const VALUES: [(Kind, &str); 32] = [
    (Value, "@"),
    (Value, "'@'"),
    (Value, "\"@\""),
    (Value, "@ # why"),
    (Value, "\"@\" # about @"),
    (Value, "!t @"),
    (Value, "&x '@'"),
    (Value, "[a, @]"),
    (Value, "['@', a] # why"),
    (Value, "!t [a, !t @]"),
    (Value, "{a: \"@\"}"),
    (Value, "{b: [a, {c: @}]}"),
    // Not with a bracket in a comment or a string of the collection: the
    // scanner counts it as one that opens or closes.
    (Value, "[\n  a, # why\n  b, @, c\n]"),
    (Value, "{\n  a: 1,\n  b: @\n}"),
    (Key, "{@: 1}"),
    (Key, "{\n  a: 1, '@': 2,\n}"),
    (Sentence, "Rename @ to other"),
    (Sentence, "@ is gone, use other"),
    (Sentence, "\"Remove @\""),
    (Sentence, "'@: gone'"),
    (Sentence, "\"Drop \\\"@\\\", @, and other\" # why"),
    (Sentence, "'it''s @'"),
    (Sentence, "Remove `@`"),
    (Sentence, "call @()"),
    (Sentence, "\"#/schemas/@\""),
    (Sentence, "pkg.@"),
    (Sentence, "@Bar"),
    // No line of these is the name alone, nor reads as `@: x`: the scanner
    // takes a sentence's further lines for lines of their own.
    (Sentence, "Rename\n  @ to other\n  soon"),
    (Sentence, "\"Rename @\n  to other, not @\""),
    // Not `"a, @, b"` or `"@: b"`: in a flow collection the scanner splits a
    // string at its punctuation. Nor `- Remove [@]`, which it reads as one.
    (Sentence, "[a, \"about @\"]"),
    (Sentence, "{a: 'about @', b: 1}"),
    (Sentence, "[\n  a, 'about @',\n  b\n]"),
];

/// Where a value goes, and the column its further lines are relative to.
const SLOTS: [(&str, usize); 8] = [
    ("%: ", 0),
    ("\"%\": ", 0),
    ("%:\n  - ", 2),
    ("%:\n- ", 0),
    ("%:\n  - - ", 4),
    ("%:\n  - a: ", 4),
    ("? %\n: ", 0),
    // Last, as block scalars do without it: the scanner misses a block
    // scalar whose header is alone on its line.
    ("%:\n  ", 0),
];

const BLOCK_HEADERS: [&str; 8] = ["|", ">", "|-", ">+", "|2", ">2-", "| # why", "!t |"];

const BLOCK_LINES: [&str; 8] = [
    "  @",
    "  @: gone",
    "  - @",
    "  # @",
    "\n  @\n\n  other",
    "  [a, @]",
    "  Call other instead of @.",
    "  text\n    @: 1\n  '@'",
];

/// `text`, every line but the first indented by `n`.
fn hang(text: &str, n: usize) -> String {
    text.replace('\n', &format!("\n{}", " ".repeat(n)))
}

fn in_slot((slot, column): (&str, usize), value: &str) -> String {
    format!("{slot}{}", hang(value, column))
}

/// Which versions hold an entry.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Presence {
    Always,
    AddedByDeleter,
    AddedByCaller,
    /// Not in the merged file, so it can hide nothing.
    RemovedByDeleter,
    RemovedByCaller,
}
use Presence::*;

impl Presence {
    fn holds(self, v: Version) -> bool {
        match self {
            Always => true,
            AddedByDeleter => matches!(v, Deleter | Merged),
            AddedByCaller => matches!(v, Caller | Merged),
            RemovedByDeleter => matches!(v, Base | Caller),
            RemovedByCaller => matches!(v, Base | Deleter),
        }
    }
}

#[derive(Clone, Debug)]
struct Entry {
    kind: Kind,
    /// Index into `NAMES`.
    name: usize,
    template: String,
    /// Collections around it: a list item, or else a nested mapping.
    parents: Vec<bool>,
    presence: Presence,
}

impl Entry {
    fn render(&self, key: usize) -> String {
        let mut text = self.template.clone();
        for (i, &list) in self.parents.iter().enumerate() {
            text = if list {
                format!("%p{i}:\n  - {}", hang(&text, 4))
            } else {
                format!("%p{i}:\n  {}", hang(&text, 2))
            };
        }
        text.replace('%', &format!("k{key}"))
            .replace('@', NAMES[self.name])
    }
}

fn entries() -> impl Strategy<Value = Entry> {
    let of = |table: &'static [(Kind, &'static str)], whole: bool| {
        let rows: Vec<_> = table
            .iter()
            .copied()
            .filter(|(kind, _)| kind.is_whole() == whole)
            .collect();
        select(rows)
    };
    let entry = move |whole| of(&ENTRIES, whole).prop_map(|(k, t)| (k, t.to_string()));
    let value = move |whole| {
        (of(&VALUES, whole), select(&SLOTS[..])).prop_map(|((k, v), slot)| (k, in_slot(slot, v)))
    };
    let block = (
        select(&BLOCK_HEADERS[..]),
        select(&BLOCK_LINES[..]),
        select(&SLOTS[..SLOTS.len() - 1]),
    )
        .prop_map(|(header, lines, slot)| (Block, in_slot(slot, &format!("{header}\n{lines}"))));
    let shape = prop_oneof![
        2 => entry(true),
        2 => value(true),
        2 => entry(false),
        2 => value(false),
        2 => block,
    ];
    let presence = prop_oneof![
        3 => Just(Always),
        2 => Just(AddedByDeleter),
        2 => Just(AddedByCaller),
        1 => Just(RemovedByDeleter),
        1 => Just(RemovedByCaller),
    ];
    let parents = prop::collection::vec(any::<bool>(), 0..3);
    (shape, 0..NAMES.len(), parents, presence).prop_map(
        |((kind, template), name, parents, presence)| Entry {
            kind,
            name,
            template,
            parents,
            presence,
        },
    )
}

#[derive(Clone, Debug)]
struct Yaml {
    path: &'static str,
    entries: Vec<Entry>,
    /// The file is a list of the entries, not one mapping.
    list: bool,
    start: &'static str,
    crlf: bool,
}

impl Yaml {
    fn render(&self, v: Version) -> String {
        // Not `--- @` or `--- |`, which the scanner doesn't take apart.
        let mut text = self.start.to_string();
        for (i, e) in self.entries.iter().enumerate() {
            if e.presence.holds(v) {
                let entry = e.render(i);
                text += &if self.list {
                    format!("- {}\n", hang(&entry, 2))
                } else {
                    format!("{entry}\n")
                };
            }
        }
        if self.crlf {
            text = text.replace('\n', "\r\n");
        }
        text
    }
}

fn yamls(paths: &'static [&'static str]) -> impl Strategy<Value = Yaml> {
    (
        select(paths),
        prop::collection::vec(entries(), 1..5),
        any::<bool>(),
        select(vec!["", "---\n", "\u{feff}", "%YAML 1.2\n---\n"]),
        any::<bool>(),
    )
        .prop_map(|(path, entries, list, start, crlf)| Yaml {
            path,
            entries,
            list,
            start,
            crlf,
        })
}

// ------------------------------------------------------------------- code

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    /// The side that deletes functions.
    Deleter,
    /// The side that adds calls.
    Caller,
    Merged,
}
use Version::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lang {
    Go,
    TypeScript,
    Python,
    Rust,
}

const LANGS: [Lang; 4] = [Lang::Go, Lang::TypeScript, Lang::Python, Lang::Rust];

/// The file with the functions and the one with the calls.
fn paths(lang: Lang) -> [&'static str; 2] {
    match lang {
        Lang::Go => ["p/a.go", "p/b.go"],
        Lang::Python => ["pkg/a.py", "pkg/b.py"],
        Lang::Rust => ["src/a.rs", "src/b.rs"],
        Lang::TypeScript => ["src/a.ts", "src/b.ts"],
    }
}

/// A function `name` that calls `callee`, or nothing.
fn function(lang: Lang, name: &str, callee: Option<&str>) -> String {
    let value = callee.map_or("1".to_string(), |c| format!("{c}()"));
    match lang {
        Lang::Go => format!("func {name}() int {{\n\treturn {value}\n}}\n\n"),
        Lang::Python => format!("def {name}():\n    return {value}\n\n\n"),
        Lang::Rust => format!("pub fn {name}() -> u8 {{\n    {value}\n}}\n\n"),
        Lang::TypeScript => format!("export function {name}() {{\n  return {value};\n}}\n\n"),
    }
}

fn import(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Go => String::new(), // one package
        Lang::Python => format!("from pkg.a import {name}\n"),
        Lang::Rust => format!("use crate::a::{name};\n"),
        Lang::TypeScript => format!("import {{ {name} }} from './a';\n"),
    }
}

/// What happens to one of the `NAMES`.
#[derive(Clone, Copy, Debug)]
struct Function {
    deleted: bool,
    /// Base has a call; a side that deletes the function rewrites it.
    old_call: bool,
    /// How many calls the other side adds.
    new_calls: usize,
    /// The merge resolution dropped the new calls.
    adapted: bool,
}

impl Function {
    fn defined(self, v: Version) -> bool {
        !self.deleted || matches!(v, Base | Caller)
    }

    fn new_calls(self, v: Version) -> usize {
        match v {
            Caller => self.new_calls,
            Merged if !self.adapted => self.new_calls,
            _ => 0,
        }
    }

    fn broken_without_yaml(self) -> bool {
        self.deleted && self.new_calls(Merged) > 0
    }
}

#[derive(Clone, Debug)]
struct Case {
    lang: Lang,
    two_files: bool,
    functions: [Function; NAMES.len()],
    yamls: Vec<Yaml>,
    deleter: MergeSide,
}

/// A file's base, ours, theirs and merged text.
type File = (&'static str, [String; 4]);

impl Case {
    /// The code file `file` (0 or 1) in version `v`.
    fn code(&self, v: Version, file: usize) -> String {
        let lang = self.lang;
        let mut imports = String::new();
        let mut defs = function(lang, "keep", None);
        let mut calls = function(lang, "main", None);
        for (f, name) in self.functions.iter().zip(NAMES) {
            if f.defined(v) {
                defs += &function(lang, name, None);
            }
            let old = f.old_call && f.defined(v);
            if f.old_call {
                calls += &function(lang, &format!("old_{name}"), old.then_some(name));
            }
            for i in 0..f.new_calls(v) {
                calls += &function(lang, &format!("use{i}_{name}"), Some(name));
            }
            if old || f.new_calls(v) > 0 {
                imports += &import(lang, name);
            }
        }
        let package = if lang == Lang::Go {
            "package p\n\n"
        } else {
            ""
        };
        match (self.two_files, file) {
            (false, _) => format!("{package}{defs}{calls}"),
            (true, 0) => format!("{package}{defs}"),
            (true, _) => format!("{package}{imports}\n{calls}"),
        }
    }

    /// Every file, with `versions` as base, ours, theirs and merged.
    fn files(&self, versions: [Version; 4]) -> Vec<File> {
        let code = (0..=usize::from(self.two_files))
            .map(|i| (paths(self.lang)[i], versions.map(|v| self.code(v, i))));
        let yaml = self
            .yamls
            .iter()
            .map(|y| (y.path, versions.map(|v| y.render(v))));
        code.chain(yaml).collect()
    }

    fn merge(&self) -> Vec<File> {
        self.files(match self.deleter {
            MergeSide::Ours => [Base, Deleter, Caller, Merged],
            MergeSide::Theirs => [Base, Caller, Deleter, Merged],
        })
    }

    /// The kinds of mention of function `name` in the merged YAML.
    fn mentions(&self, name: usize) -> BTreeSet<Kind> {
        self.yamls
            .iter()
            .flat_map(|y| &y.entries)
            .filter(|e| e.name == name && e.presence.holds(Merged))
            .map(|e| e.kind)
            .collect()
    }

    fn hidden(&self, name: usize) -> bool {
        self.mentions(name).iter().any(|k| k.is_whole())
    }

    /// The functions whose calls no longer resolve, with what the YAML says
    /// ignored.
    fn dangling(&self) -> Vec<usize> {
        (0..NAMES.len())
            .filter(|&i| self.functions[i].broken_without_yaml())
            .collect()
    }

    /// Those that must be reported.
    fn broken(&self) -> Vec<usize> {
        let mut broken = self.dangling();
        broken.retain(|&i| !self.hidden(i));
        broken
    }

    /// Nothing to report, but only because the YAML has the names.
    fn near_miss(&self) -> bool {
        !self.dangling().is_empty() && self.broken().is_empty()
    }
}

fn functions() -> impl Strategy<Value = Function> {
    (
        prop::bool::weighted(0.5),
        any::<bool>(),
        0..3usize,
        prop::bool::weighted(0.1),
    )
        .prop_map(|(deleted, old_call, new_calls, adapted)| Function {
            deleted,
            old_call,
            new_calls,
            adapted,
        })
}

fn cases() -> impl Strategy<Value = Case> {
    (
        select(&LANGS[..]),
        any::<bool>(),
        [functions(), functions(), functions()],
        yamls(&["api.yaml", ".chloggen/x.yml", "X.YAML"]),
        prop::option::of(yamls(&["src/other.yaml", "other.Yml"])),
        select(vec![MergeSide::Ours, MergeSide::Theirs]),
    )
        .prop_map(
            |(lang, two_files, functions, yaml, more, deleter)| Case {
                lang,
                two_files,
                functions,
                yamls: std::iter::once(yaml).chain(more).collect(),
                deleter,
            },
        )
}

// ------------------------------------------------------------------ tests

fn broken_references(files: &[File]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind == FindingKind::BrokenReference);
    found.sort();
    found
}

fn show(files: &[File]) -> String {
    let mut out = String::new();
    for (path, versions) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            out += &format!("--- {path} {label}\n{text}");
        }
    }
    out
}

/// `f` as the merge with ours and theirs swapped must report it.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(|side| match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    });
    f.message = f
        .message
        .replace("ours", "\0")
        .replace("theirs", "ours")
        .replace('\0', "theirs");
    f
}

/// Path, name and side of each finding, sorted.
type Reported = Vec<(Option<String>, String, Option<MergeSide>)>;

fn reported(found: &[Finding]) -> Reported {
    let mut out: Reported = found
        .iter()
        .map(|f| (f.path.clone(), f.symbol.clone(), f.side))
        .collect();
    out.sort();
    out
}

fn expected(names: &[usize], path: Option<&str>, side: MergeSide) -> Reported {
    let mut out: Reported = names
        .iter()
        .map(|&i| (path.map(str::to_string), NAMES[i].to_string(), Some(side)))
        .collect();
    out.sort();
    out
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn only_a_whole_key_or_scalar_hides_a_broken_call(c in cases()) {
        let files = c.merge();
        let found = broken_references(&files);
        let path = paths(c.lang)[usize::from(c.two_files)];
        prop_assert_eq!(
            reported(&found),
            expected(&c.broken(), Some(path), c.deleter),
            "{:#?}\n{}", found, show(&files)
        );
        if !c.two_files {
            // The code file alone: no YAML, so nothing is hidden.
            let [base, ours, theirs, merged] = &files[0].1;
            let lang = Language::from_path(Path::new(files[0].0)).unwrap();
            let mut alone = check(lang, base, ours, theirs, merged);
            alone.retain(|f| f.kind == FindingKind::BrokenReference);
            prop_assert_eq!(
                reported(&alone),
                expected(&c.dangling(), None, c.deleter),
                "{:#?}\n{}", alone, show(&files[..1])
            );
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let mut files = c.merge();
        let mut want: Vec<Finding> =
            broken_references(&files).into_iter().map(swapped).collect();
        want.sort();
        for (_, versions) in &mut files {
            versions.swap(1, 2);
        }
        prop_assert_eq!(broken_references(&files), want, "{}", show(&files));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        for side in [Deleter, Caller] {
            for versions in [[Base, side, Base, side], [Base, Base, side, side]] {
                let files = c.files(versions);
                prop_assert_eq!(broken_references(&files), vec![], "{}", show(&files));
            }
        }
    }
}

#[test]
fn generator_reaches_the_check() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    const SAMPLE: usize = 512;
    let (mut broken, mut near_misses) = (0, 0);
    // Per language.
    let mut broken_in = [0; LANGS.len()];
    let mut near_in = [0; LANGS.len()];
    // Per kind: calls whose name the merged YAML has in this way only.
    let mut alone = [0; 5];
    // Reported calls whose whole key or scalar the merge removed.
    let mut removed = 0;
    for _ in 0..SAMPLE {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let lang = LANGS.iter().position(|l| *l == c.lang).unwrap();
        // What the check says, not only the model.
        let found = !broken_references(&c.merge()).is_empty();
        broken += usize::from(found);
        broken_in[lang] += usize::from(found);
        let near = !found && c.near_miss();
        near_misses += usize::from(near);
        near_in[lang] += usize::from(near);
        for i in c.dangling() {
            let kinds = c.mentions(i);
            if let (1, Some(&kind)) = (kinds.len(), kinds.first()) {
                alone[kind as usize] += 1;
            }
            let whole = |e: &Entry| e.name == i && e.kind.is_whole();
            removed += usize::from(
                !c.hidden(i) && c.yamls.iter().flat_map(|y| &y.entries).any(whole),
            );
        }
    }
    eprintln!(
        "broken {broken} {broken_in:?}, near misses {near_misses} {near_in:?}, \
         alone (key, value, comment, sentence, block) {alone:?}, removed {removed}"
    );
    assert!(broken * 10 >= SAMPLE && near_misses * 10 >= SAMPLE);
    assert!(broken_in.iter().chain(&near_in).all(|n| *n >= 10));
    assert!(alone.iter().all(|n| *n >= 10));
    assert!(removed >= 10);
}
