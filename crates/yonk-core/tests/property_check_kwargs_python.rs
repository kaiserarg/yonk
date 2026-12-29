//! Check Python keyword arguments (`checks/kwargs_python.rs`) against a model
//! of how Python binds a call's arguments: one side changes the parameters of
//! a top-level function, the other adds calls written for the old ones.
//!
//! Every call fits the parameters of its own side: the check is documented to
//! say nothing about a side that was broken before the merge.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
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

const NAMES: [&str; 6] = ["path", "size", "mode", "flag", "limit", "owner"];
const FUNCTIONS: [&str; 2] = ["load", "store"];
const PATHS: [&str; 2] = ["pkg/lib.py", "pkg/app.py"];
/// How the second file gets at the functions: the import, and what a call
/// puts before the name.
const IMPORTS: [(&str, &str); 5] = [
    ("from .lib import load, store", ""),
    ("from pkg.lib import (load, store)", ""),
    ("import pkg.lib", "pkg.lib."),
    ("import pkg.lib as m", "m."),
    ("from . import other\nimport pkg.lib as lib", "lib."),
];
/// The first `IMPORTS` that import the functions by name.
const BY_NAME: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    PositionalOnly,
    Plain,
    KeywordOnly,
}
use Kind::*;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Param {
    /// Index into `NAMES`.
    name: usize,
    kind: Kind,
    default: bool,
    typed: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Signature {
    params: Vec<Param>,
    /// `*args`.
    variadic: bool,
    /// `**rest`.
    splat: bool,
}

impl Signature {
    /// Put the parameters in an order Python accepts: by kind, and no
    /// positional one without a default after one with.
    fn normalize(mut self) -> Self {
        self.params.sort_by_key(|p| p.kind);
        let mut default = false;
        for p in self.params.iter_mut().filter(|p| p.kind != KeywordOnly) {
            default |= p.default;
            p.default = default;
        }
        self
    }

    fn render(&self) -> String {
        let mut out = Vec::new();
        let of = |kind| {
            self.params
                .iter()
                .filter(move |p| p.kind == kind)
                .map(|p| {
                    let ty = if p.typed { ": int" } else { "" };
                    let default = if p.default { " = 0" } else { "" };
                    format!("{}{ty}{default}", NAMES[p.name])
                })
                .collect::<Vec<_>>()
        };
        out.extend(of(PositionalOnly));
        if !out.is_empty() {
            out.push("/".into());
        }
        out.extend(of(Plain));
        let keyword_only = of(KeywordOnly);
        if self.variadic {
            out.push("*args".into());
        } else if !keyword_only.is_empty() {
            out.push("*".into());
        }
        out.extend(keyword_only);
        if self.splat {
            out.push("**rest".into());
        }
        out.join(", ")
    }

    /// The model: bind `args` the way Python does. `Err` is a `TypeError`.
    fn bind(&self, args: &Args) -> Result<(), Refusal> {
        let mut bound = [false; NAMES.len()];
        let mut refusal = Refusal::default();
        let mut slots = self.params.iter().filter(|p| p.kind != KeywordOnly);
        for _ in 0..args.positional {
            match slots.next() {
                Some(p) => bound[p.name] = true,
                None => refusal.too_many |= !self.variadic,
            }
        }
        for &k in &args.keywords {
            match self.params.iter().find(|p| p.name == k) {
                Some(p) if p.kind != PositionalOnly => {
                    if bound[k] {
                        refusal.twice.insert(NAMES[k]);
                    }
                    bound[k] = true;
                }
                // `**rest` takes it, also next to a positional-only
                // parameter of that name.
                _ if self.splat => {}
                Some(_) => {
                    refusal.positional_only.insert(NAMES[k]);
                }
                None => {
                    refusal.unknown.insert(NAMES[k]);
                }
            }
        }
        refusal.missing = self.params.iter().any(|p| !p.default && !bound[p.name]);
        if refusal == Refusal::default() {
            Ok(())
        } else {
            Err(refusal)
        }
    }
}

/// Everything Python could object to in one call.
#[derive(Clone, Debug, Default, PartialEq)]
struct Refusal {
    too_many: bool,
    /// A parameter without a default gets no value.
    missing: bool,
    /// Keywords that name no parameter.
    unknown: BTreeSet<&'static str>,
    /// Keywords that name a positional-only parameter.
    positional_only: BTreeSet<&'static str>,
    /// Keywords whose parameter a positional argument already fills.
    twice: BTreeSet<&'static str>,
}

impl Refusal {
    fn keywords(&self) -> impl Iterator<Item = &'static str> + '_ {
        let all = self.unknown.iter().chain(&self.positional_only);
        all.chain(&self.twice).copied()
    }
}

#[derive(Clone, Debug)]
struct Args {
    positional: usize,
    /// Indices into `NAMES`.
    keywords: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Star {
    No,
    /// `*xs`
    List,
    /// `**opts`
    Dict,
}

/// How a call is written, whatever parameters it is written for.
#[derive(Clone, Debug)]
struct Style {
    /// Picks how many arguments are positional.
    positional: usize,
    /// Which parameters with a default to set.
    mask: u8,
    /// Sort key of each name, for shuffled keywords.
    order: [u8; 6],
    star: Star,
    form: usize,
    /// In the second file, if there is one.
    use_file: bool,
    /// The merge resolution rewrote it for the new parameters.
    adapted: bool,
}

const FORMS: usize = 6;
const SHADOWS: usize = 5;

impl Style {
    /// Arguments that fit `signature`.
    fn write_for(&self, signature: &Signature) -> Args {
        let slots: Vec<&Param> = signature
            .params
            .iter()
            .filter(|p| p.kind != KeywordOnly)
            .collect();
        let least = slots
            .iter()
            .filter(|p| p.kind == PositionalOnly && !p.default)
            .count();
        // One more for `*args`.
        let most = slots.len() + usize::from(signature.variadic);
        let positional = least + self.positional % (most - least + 1);
        let mut keywords: Vec<usize> = slots
            .iter()
            .skip(positional)
            .filter(|p| p.kind == Plain)
            .copied()
            .chain(signature.params.iter().filter(|p| p.kind == KeywordOnly))
            .filter(|p| !p.default || self.mask & (1 << p.name) != 0)
            .map(|p| p.name)
            .collect();
        keywords.sort_by_key(|k| self.order[*k]);
        Args {
            positional,
            keywords,
        }
    }

    /// A function `caller` that calls `name`, reached by `prefix`, or a local
    /// of that name.
    fn render(&self, caller: &str, prefix: &str, name: &str, args: &Args, shadow: bool) -> String {
        let mut items = vec!["x".to_string(); args.positional];
        if self.star == Star::List {
            items.push("*xs".into());
        }
        items.extend(args.keywords.iter().map(|k| format!("{}=x", NAMES[*k])));
        if self.star == Star::Dict {
            items.push("**opts".into());
        }
        let list = items.join(", ");
        let call = format!("{prefix}{name}({list})");
        let head = format!("def {caller}(x, xs, opts):\n");
        if shadow {
            let call = format!("{name}({list})");
            return match self.form % SHADOWS {
                0 => format!("def {caller}(x, xs, opts, {name}):\n    return {call}\n"),
                1 => format!("{head}    {name} = opts[0]\n    return {call}\n"),
                2 => format!(
                    "{head}    def {name}(*args, **rest):\n        return rest\n\n    return {call}\n"
                ),
                3 => format!("{head}    return lambda {name}: {call}\n"),
                _ => format!("{head}    for {name} in xs:\n        {call}\n"),
            };
        }
        match self.form % FORMS {
            0 => format!("{head}    return {call}\n"),
            1 => format!("{head}    y = {call}\n    return y\n"),
            2 => format!("{head}    if {call}:\n        print(str({call}))\n"),
            3 => format!("{head}    return [{call} for x in xs]\n"),
            4 => {
                let lines: String = items.iter().map(|i| format!("        {i},\n")).collect();
                format!("{head}    return {prefix}{name}(  # why\n{lines}    )\n")
            }
            _ => format!("{head}    return lambda x: {call}\n"),
        }
    }

    /// How many calls `render` writes.
    fn calls(&self) -> usize {
        1 + usize::from(self.form % FORMS == 2)
    }
}

/// What decides whether the check may judge a function's calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Shape {
    Judged,
    /// `**rest` in the old parameters, the new ones, or both.
    SplatOld,
    SplatNew,
    SplatBoth,
    /// By a decorator the merge doesn't show.
    Decorated,
    /// Defined twice.
    Repeated,
    /// Each added call is to a local of the same name.
    Shadowed,
}
use Shape::*;

#[derive(Clone, Debug)]
struct Function {
    shape: Shape,
    old: Signature,
    new: Signature,
    /// The side that changes the parameters; the other one adds calls.
    changer: MergeSide,
    added: Vec<Style>,
    /// A call in base, which the changing side rewrites.
    existing: Option<Style>,
    /// A call the changing side adds.
    own: Option<Style>,
}

/// A call as one version has it.
struct Call<'a> {
    caller: String,
    style: &'a Style,
    args: Args,
    /// Added by the side that knows only the old parameters.
    added: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Side(MergeSide),
    Merged,
}
use Version::*;

const VERSIONS: [Version; 4] = [Base, Side(MergeSide::Ours), Side(MergeSide::Theirs), Merged];

impl Function {
    fn signature(&self, version: Version) -> &Signature {
        if version == Merged || version == Side(self.changer) {
            &self.new
        } else {
            &self.old
        }
    }

    fn calls(&self, version: Version) -> Vec<Call<'_>> {
        let signature = self.signature(version);
        let mut out = Vec::new();
        let mut push = |caller: String, style, signature: &Signature, added| {
            out.push(Call {
                caller,
                style,
                args: Style::write_for(style, signature),
                added,
            });
        };
        if let Some(style) = &self.existing {
            push("existing".into(), style, signature, false);
        }
        if let (Some(style), true) = (&self.own, version == Merged || version == Side(self.changer))
        {
            push("own".into(), style, signature, false);
        }
        if version == Merged || version == Side(flip(self.changer)) {
            for (i, style) in self.added.iter().enumerate() {
                let signature = if version == Merged && style.adapted {
                    &self.new
                } else {
                    &self.old
                };
                push(format!("added{i}"), style, signature, true);
            }
        }
        out
    }
}

fn flip(side: MergeSide) -> MergeSide {
    match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    }
}

#[derive(Clone, Debug)]
struct Case {
    /// Of the names `FUNCTIONS`.
    functions: [Function; 2],
    /// An index into `IMPORTS` if there is a second file.
    import: Option<usize>,
    /// The second file does not exist before its first call.
    fresh: bool,
}

/// Base, ours, theirs and merged text.
type Versions = [String; 4];

/// What the check must say about one function in one file.
#[derive(Clone, Debug, Default, PartialEq)]
struct Broken {
    /// Calls with a keyword argument that no longer fit.
    count: usize,
    refused: BTreeSet<&'static str>,
    /// A call without one doesn't fit either. `arity` may report that, and
    /// then this check does not repeat it.
    positional: bool,
}

impl Case {
    fn file_of(&self, style: &Style) -> usize {
        usize::from(self.import.is_some() && style.use_file)
    }

    fn render(&self, version: Version, file: usize) -> String {
        let mut defs = String::new();
        let mut callers = String::new();
        let mut decorated = false;
        let prefix = match self.import {
            Some(i) if file == 1 => IMPORTS[i].1,
            _ => "",
        };
        for (f, name) in self.functions.iter().zip(FUNCTIONS) {
            if f.shape == Repeated {
                defs += &format!("\n\ndef {name}():\n    return None\n");
            }
            defs += "\n\n";
            if f.shape == Decorated {
                decorated = true;
                defs += "@traced\n";
            }
            let params = f.signature(version).render();
            defs += &format!("def {name}({params}):\n    return 0\n");
            for c in f.calls(version) {
                if self.file_of(c.style) == file {
                    let caller = format!("{}_{name}", c.caller);
                    let shadow = c.added && f.shape == Shadowed;
                    callers += "\n\n";
                    callers += &c.style.render(&caller, prefix, name, &c.args, shadow);
                }
            }
        }
        match self.import {
            Some(_) if file == 1 && self.fresh && callers.is_empty() => String::new(),
            Some(i) if file == 1 => format!("{}\n{callers}", IMPORTS[i].0),
            _ if decorated => format!("from tools import traced\n{defs}{callers}"),
            _ => format!("import os\n{defs}{callers}"),
        }
    }

    fn files(&self) -> Vec<Versions> {
        (0..=usize::from(self.import.is_some()))
            .map(|file| VERSIONS.map(|v| self.render(v, file)))
            .collect()
    }

    /// The broken calls, by file and function (indices).
    fn broken(&self) -> BTreeMap<(usize, usize), Broken> {
        let mut out: BTreeMap<_, Broken> = BTreeMap::new();
        for (i, f) in self.functions.iter().enumerate() {
            if f.shape != Judged {
                continue;
            }
            for c in f.calls(Merged) {
                let Err(refusal) = f.new.bind(&c.args) else {
                    continue;
                };
                if c.style.star != Star::No {
                    continue;
                }
                let entry = out.entry((self.file_of(c.style), i)).or_default();
                if c.args.keywords.is_empty() {
                    entry.positional = true;
                } else {
                    entry.count += c.style.calls();
                    entry.refused.extend(refusal.keywords());
                }
            }
        }
        // Without a keyword argument it is `arity`'s.
        out.retain(|_, b| b.count > 0);
        out
    }

    /// The functions whose new parameters differ, with a call by keyword that
    /// the other side added and the merge kept as it was.
    fn tempting(&self) -> impl Iterator<Item = (&Function, Call<'_>)> {
        self.functions
            .iter()
            .filter(|f| f.old != f.new)
            .flat_map(|f| f.calls(Merged).into_iter().map(move |c| (f, c)))
            .filter(|(_, c)| c.added && !c.style.adapted && !c.args.keywords.is_empty())
    }

    fn context(&self) -> String {
        let mut out = String::new();
        for (path, versions) in PATHS.iter().zip(self.files()) {
            for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
                out += &format!("--- {path} {label}\n{text}");
            }
        }
        out
    }
}

/// Every argument count finding: this check's and `arity`'s.
fn mismatches(files: &[Versions]) -> Vec<Finding> {
    let mut found = match files {
        [[base, ours, theirs, merged]] => check(Language::Python, base, ours, theirs, merged),
        _ => {
            let versions: Vec<FileVersions> = PATHS
                .iter()
                .zip(files)
                .map(|(path, [base, ours, theirs, merged])| FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                })
                .collect();
            check_merge(&versions)
        }
    };
    found.retain(|f| f.kind == FindingKind::ArityMismatch);
    found
}

/// Whether the finding is this check's. `arity` has the same kind, but says
/// "changed `load` to take ..".
fn by_keyword(f: &Finding) -> bool {
    f.message.contains(" changed the parameters of `")
}

fn keyword_findings(files: &[Versions]) -> Vec<Finding> {
    let mut found = mismatches(files);
    found.retain(by_keyword);
    found
}

#[derive(Clone, Debug)]
enum Edit {
    Rename(usize),
    Remove(usize),
    Add(usize, Kind, bool),
    Move(usize, Kind),
    Default(usize),
    Swap(usize),
    Variadic,
}

impl Edit {
    fn apply(&self, s: &mut Signature) {
        // For a new parameter or a new name.
        let unused = (0..NAMES.len()).find(|n| s.params.iter().all(|p| p.name != *n));
        let len = s.params.len();
        match *self {
            Edit::Variadic => s.variadic = !s.variadic,
            Edit::Add(at, kind, default) => {
                if let Some(name) = unused {
                    let typed = false;
                    let param = Param {
                        name,
                        kind,
                        default,
                        typed,
                    };
                    s.params.insert(at % (len + 1), param);
                }
            }
            _ if len == 0 => {}
            Edit::Rename(at) => {
                if let Some(name) = unused {
                    s.params[at % len].name = name;
                }
            }
            Edit::Remove(at) => {
                s.params.remove(at % len);
            }
            Edit::Move(at, kind) => s.params[at % len].kind = kind,
            Edit::Default(at) => s.params[at % len].default ^= true,
            Edit::Swap(at) => s.params.swap(at % len, (at + 1) % len),
        }
    }
}

fn kinds() -> impl Strategy<Value = Kind> {
    prop_oneof![1 => Just(PositionalOnly), 3 => Just(Plain), 2 => Just(KeywordOnly)]
}

fn edits() -> impl Strategy<Value = Edit> {
    let at = 0usize..60;
    prop_oneof![
        3 => at.clone().prop_map(Edit::Rename),
        2 => at.clone().prop_map(Edit::Remove),
        3 => (at.clone(), kinds(), any::<bool>()).prop_map(|(at, k, d)| Edit::Add(at, k, d)),
        4 => (at.clone(), kinds()).prop_map(|(at, k)| Edit::Move(at, k)),
        1 => at.clone().prop_map(Edit::Default),
        2 => at.prop_map(Edit::Swap),
        1 => Just(Edit::Variadic),
    ]
}

fn signatures() -> impl Strategy<Value = Signature> {
    (
        Just((0..NAMES.len()).collect::<Vec<_>>()).prop_shuffle(),
        prop::collection::vec((kinds(), any::<bool>(), any::<bool>()), 1..5),
        prop::bool::weighted(0.15),
    )
        .prop_map(|(names, params, variadic)| {
            let params = params
                .into_iter()
                .zip(names)
                .map(|((kind, default, typed), name)| Param {
                    name,
                    kind,
                    default,
                    typed,
                })
                .collect();
            Signature {
                params,
                variadic,
                splat: false,
            }
            .normalize()
        })
}

fn styles() -> impl Strategy<Value = Style> {
    (
        0usize..60,
        any::<u8>(),
        any::<[u8; 6]>(),
        prop_oneof![8 => Just(Star::No), 1 => Just(Star::List), 1 => Just(Star::Dict)],
        0..FORMS * SHADOWS,
        any::<bool>(),
        prop::bool::weighted(0.15),
    )
        .prop_map(
            |(positional, mask, order, star, form, use_file, adapted)| Style {
                positional,
                mask,
                order,
                star,
                form,
                use_file,
                adapted,
            },
        )
}

fn functions() -> impl Strategy<Value = Function> {
    let shapes = prop_oneof![
        8 => Just(Judged),
        1 => Just(SplatOld),
        1 => Just(SplatNew),
        1 => Just(SplatBoth),
        2 => Just(Decorated),
        2 => Just(Repeated),
        2 => Just(Shadowed),
    ];
    (
        shapes,
        signatures(),
        prop::collection::vec(edits(), 1..4),
        prop_oneof![Just(MergeSide::Ours), Just(MergeSide::Theirs)],
        prop::collection::vec(styles(), 0..4),
        prop::option::of(styles()),
        prop::option::of(styles()),
    )
        .prop_map(|(shape, mut old, edits, changer, added, existing, own)| {
            let mut new = old.clone();
            for e in &edits {
                e.apply(&mut new);
            }
            let mut new = new.normalize();
            old.splat = matches!(shape, SplatOld | SplatBoth);
            new.splat = matches!(shape, SplatNew | SplatBoth);
            Function {
                shape,
                old,
                new,
                changer,
                added,
                existing,
                own,
            }
        })
}

fn cases() -> impl Strategy<Value = Case> {
    (
        [functions(), functions()],
        prop::option::of(0..IMPORTS.len()),
        any::<bool>(),
    )
        .prop_map(|(functions, mut import, fresh)| {
            // Through a module no local can hide the function.
            if functions.iter().any(|f| f.shape == Shadowed) {
                import = import.map(|i| i % BY_NAME);
            }
            Case {
                functions,
                import,
                fresh,
            }
        })
}

/// A finding as the other order of the sides words it.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(flip);
    let words = f.message.split(' ').map(|w| match w {
        "ours" => "theirs",
        "theirs" => "ours",
        w => w,
    });
    f.message = words.collect::<Vec<_>>().join(" ");
    f
}

fn sorted(mut found: Vec<Finding>) -> Vec<Finding> {
    found.sort_by(|a, b| (&a.path, &a.symbol).cmp(&(&b.path, &b.symbol)));
    found
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn agrees_with_python(c in cases()) {
        // The generator's promise: each side's calls fit its own parameters.
        for v in &VERSIONS[..3] {
            for f in &c.functions {
                for call in f.calls(*v) {
                    prop_assert_eq!(f.signature(*v).bind(&call.args), Ok(()), "{}", c.context());
                }
            }
        }
        let all = mismatches(&c.files());
        let expected = c.broken();
        let ctx = || format!("expected {expected:#?}\nfound {all:#?}\n{}", c.context());
        let path = |file: usize| c.import.map(|_| PATHS[file]);
        for (&(file, function), broken) in &expected {
            let here: Vec<&Finding> = all
                .iter()
                .filter(|f| f.path.as_deref() == path(file) && f.symbol == FUNCTIONS[function])
                .collect();
            prop_assert_eq!(here.len(), 1, "{}", ctx());
            prop_assert_eq!(here[0].side, Some(c.functions[function].changer), "{}", ctx());
            if !by_keyword(here[0]) {
                prop_assert!(broken.positional, "{}", ctx());
                continue;
            }
            // It counts the calls and lists the keywords.
            let message = &here[0].message;
            let s = if broken.count == 1 { "" } else { "s" };
            let count = format!(" added {} call{s} ", broken.count);
            prop_assert!(message.contains(&count), "{}", ctx());
            let listed: BTreeSet<&str> = NAMES
                .into_iter()
                .filter(|k| message.contains(&format!("`{k}`")))
                .collect();
            prop_assert_eq!(&listed, &broken.refused, "{}", ctx());
        }
        // And nothing else.
        for f in all.iter().filter(|f| by_keyword(f)) {
            let known = expected.keys().any(|&(file, function)| {
                f.path.as_deref() == path(file) && f.symbol == FUNCTIONS[function]
            });
            prop_assert!(known, "{}", ctx());
        }
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        // Also when that side breaks its own calls: the merged text as a side.
        for edited in 1..4 {
            for ours in [true, false] {
                let files: Vec<Versions> = c
                    .files()
                    .iter()
                    .map(|v| {
                        let (base, edited) = (v[0].clone(), v[edited].clone());
                        if ours {
                            [base.clone(), edited.clone(), base, edited]
                        } else {
                            [base.clone(), base, edited.clone(), edited]
                        }
                    })
                    .collect();
                let found = keyword_findings(&files);
                prop_assert!(found.is_empty(), "{found:#?}\n{files:#?}");
            }
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let files = c.files();
        let mut other = files.clone();
        for versions in &mut other {
            versions.swap(1, 2);
        }
        let there = keyword_findings(&other).into_iter().map(swapped).collect();
        prop_assert_eq!(sorted(keyword_findings(&files)), sorted(there), "{}", c.context());
    }
}

#[test]
fn generator_reaches_the_check() {
    const SAMPLES: usize = 1024;
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let (mut broken, mut near) = (0, 0);
    // Reported in a file of its own, and in the second file by import.
    let mut alone = 0;
    let mut by_import = [0; IMPORTS.len()];
    // Why a reported call fails.
    let mut why: BTreeMap<&str, usize> = BTreeMap::new();
    // Calls that must stay unreported, by the reason.
    let mut quiet: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..SAMPLES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let expected = c.broken();
        broken += usize::from(!expected.is_empty());
        near += usize::from(expected.is_empty() && c.tempting().next().is_some());
        for f in keyword_findings(&c.files()) {
            match c.import {
                None => alone += 1,
                Some(i) if f.path.as_deref() == Some(PATHS[1]) => by_import[i] += 1,
                Some(_) => {}
            }
        }
        for (f, call) in c.tempting() {
            // What Python would say without the `**rest`.
            let plain = Signature {
                splat: false,
                ..f.new.clone()
            };
            let Err(refusal) = plain.bind(&call.args) else {
                *quiet.entry("still fits").or_default() += 1;
                continue;
            };
            let reason = match (f.shape, call.style.star) {
                (SplatOld, _) => "**rest before",
                (SplatNew, _) => "**rest after",
                (SplatBoth, _) => "**rest",
                (Decorated, _) => "decorated",
                (Repeated, _) => "repeated",
                (Shadowed, _) => "shadowed",
                (Judged, Star::List) => "*xs",
                (Judged, Star::Dict) => "**opts",
                (Judged, Star::No) => {
                    let only_missing = refusal.missing
                        && !refusal.too_many
                        && refusal.keywords().next().is_none();
                    for (reason, hit) in [
                        ("unknown", !refusal.unknown.is_empty()),
                        ("positional-only", !refusal.positional_only.is_empty()),
                        ("twice", !refusal.twice.is_empty()),
                        ("too many", refusal.too_many),
                        ("only missing", only_missing),
                    ] {
                        *why.entry(reason).or_default() += usize::from(hit);
                    }
                    continue;
                }
            };
            *quiet.entry(reason).or_default() += 1;
        }
    }
    eprintln!(
        "of {SAMPLES}: broken {broken}, near misses {near}; alone {alone}, \
         by import {by_import:?}, why {why:?}, quiet {quiet:?}"
    );
    assert!(broken * 10 >= SAMPLES && near * 10 >= SAMPLES);
    assert!(alone >= 10 && by_import.iter().all(|n| *n >= 3));
    assert!(why.len() == 5 && why.values().all(|n| *n >= 5));
    assert!(quiet.len() == 9 && quiet.values().all(|n| *n >= 5));
}
