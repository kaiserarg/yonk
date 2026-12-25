//! Check literals of Rust enum variants (`checks/fields.rs`, "Enum variants")
//! against a small model of rustc: one side adds or removes a field of a
//! variant, the other adds literals and patterns written for the old fields.
//!
//! A case is a list of variants and uses, each with the side that wrote it.
//! The model reads only that list, and so does the merged text: the merge
//! engine is not involved.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use proptest::{
    prelude::*,
    sample::select,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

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

// Some names start with another: only whole names may match.
const NAMES: [&str; 8] = ["id", "id2", "name", "size", "kind", "kinds", "path", "note"];

/// The variants with named fields, as (enum, variant). `F::V` starts with the
/// fields of `E::V`.
const VARIANTS: [(&str, &str); 3] = [("E", "V"), ("E", "W"), ("F", "V")];

/// Indexes into `NAMES`, in the order written.
type Fields = Vec<usize>;

/// The sides whose work a version has: base has none, the merge both.
type Version = u8;
const BASE: Version = 0;
const OURS: Version = 1;
const THEIRS: Version = 2;
const MERGED: Version = OURS | THEIRS;

fn same_set(a: &[usize], b: &[usize]) -> bool {
    a.iter().collect::<BTreeSet<_>>() == b.iter().collect::<BTreeSet<_>>()
}

// -------------------------------------------------------------------- Cases

#[derive(Clone, Debug)]
struct Variant {
    old: Fields,
    new: Fields,
    /// The side that made `old` into `new`; `BASE`: neither.
    by: Version,
}

impl Variant {
    fn fields(&self, version: Version) -> &Fields {
        if version & self.by != 0 {
            &self.new
        } else {
            &self.old
        }
    }
}

/// How a use names the variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    /// `E::V`
    Name,
    /// `crate::model::E::V`
    FullPath,
    /// `use crate::model::E::V;`, then `V`
    UseVariant,
    /// `use crate::model::E as R;`, then `R::V`
    UseEnumAs,
    /// `E::V` in a `mod` with `use super::*;`
    InnerMod,
    /// `Self::V` in `impl E`
    Impl,
    /// `Self::V` in `impl Make for E`
    TraitImpl,
    /// `Self::V` in `impl A`, where `type A = E;`: the check can't tell the enum.
    AliasImpl,
    /// `Self::V` in an `impl` for another crate's enum: likewise.
    OutsideImpl,
}
use Place::*;

/// The places whose enum the check can tell.
const TOLD: [Place; 7] = [
    Name, FullPath, UseVariant, UseEnumAs, InnerMod, Impl, TraitImpl,
];

impl Place {
    fn in_impl(self) -> bool {
        matches!(self, Impl | TraitImpl | AliasImpl | OutsideImpl)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Form {
    // Literals.
    Let,
    Argument,
    InVec,
    /// In a macro other than `vec!`, which the check does not read.
    Dbg,
    // Patterns.
    Match,
    IfLet,
    LetElse,
    Matches,
    VecMatches,
}
use Form::*;

const PATTERNS: [Form; 5] = [Match, IfLet, LetElse, Matches, VecMatches];

/// A literal or pattern of a variant, in a function of its own.
#[derive(Clone, Debug)]
struct Use {
    by: Version,
    /// Index into `VARIANTS`.
    variant: usize,
    place: Place,
    form: Form,
    /// Sort key of each name.
    order: [u8; 8],
    /// A pattern ending in `..`, which names only the fields in `mask`.
    dots: bool,
    mask: u8,
    /// `id` rather than `id: 1`.
    shorthand: bool,
    multiline: bool,
    /// The merge resolution rewrote it for the merged fields.
    adapted: bool,
    in_use_file: bool,
}

#[derive(Clone, Debug)]
struct Case {
    variants: [Variant; 3],
    uses: Vec<Use>,
    two_files: bool,
}

impl Use {
    fn is_pattern(&self) -> bool {
        PATTERNS.contains(&self.form)
    }

    /// A literal the check promises to read. (In a `vec!` it reads only
    /// literals with a path.)
    fn judged(&self) -> bool {
        !self.is_pattern()
            && TOLD.contains(&self.place)
            && self.form != Dbg
            && !(self.form == InVec && self.place == UseVariant)
    }
}

impl Case {
    /// The fields `u` names in `version`.
    fn keys(&self, u: &Use, version: Version) -> Fields {
        // Its author saw the fields of their own side. A use in base is kept
        // up to date by the side that changes the variant.
        let seen = if u.by == BASE || (u.adapted && version == MERGED) {
            version
        } else {
            u.by
        };
        let mut keys = self.variants[u.variant].fields(seen).clone();
        if u.is_pattern() && u.dots {
            keys.retain(|k| u.mask & (1 << k) != 0);
        }
        keys.sort_by_key(|k| (u.order[*k], *k));
        keys
    }

    /// The model: whether `u` compiles in the merge, if it is of variant `v`.
    fn fits(&self, u: &Use, v: usize) -> bool {
        let keys = self.keys(u, MERGED);
        let fields = self.variants[v].fields(MERGED);
        if u.is_pattern() && u.dots {
            keys.iter().all(|k| fields.contains(k))
        } else {
            same_set(&keys, fields)
        }
    }

    /// A literal that must be reported.
    fn broken(&self, u: &Use) -> bool {
        u.judged() && !self.fits(u, u.variant)
    }

    /// The findings of the merge, as (path, variant) -> number of literals.
    fn expected(&self) -> BTreeMap<(&'static str, usize), usize> {
        let mut out = BTreeMap::new();
        for u in self.uses.iter().filter(|u| self.broken(u)) {
            let path = self.paths()[self.file_of(u)];
            *out.entry((path, u.variant)).or_default() += 1;
        }
        out
    }

    fn near_miss(&self, u: &Use) -> Option<Near> {
        let v = &self.variants[u.variant];
        let other_side = |v: &Variant| u.by != BASE && v.by != BASE && u.by != v.by;
        if u.is_pattern() {
            return (u.dots
                && other_side(v)
                && !same_set(&v.old, &v.new)
                && self.fits(u, u.variant))
            .then_some(Near::Dots);
        }
        if !TOLD.contains(&u.place) {
            return (other_side(v) && !self.fits(u, u.variant)).then_some(Near::UnknownSelf);
        }
        if !u.judged() || self.broken(u) {
            return None;
        }
        if u.variant == 2 && other_side(&self.variants[0]) && !self.fits(u, 0) {
            return Some(Near::OtherEnum);
        }
        (other_side(v) && self.keys(u, MERGED) != *v.fields(MERGED)).then_some(Near::Reordered)
    }

    // ------------------------------------------------------------ Rendering

    fn paths(&self) -> &'static [&'static str] {
        if self.two_files {
            &["src/model.rs", "src/usage.rs"]
        } else {
            &["src/lib.rs"]
        }
    }

    fn file_of(&self, u: &Use) -> usize {
        usize::from(self.two_files && u.in_use_file)
    }

    fn render(&self, version: Version, file: usize) -> String {
        let mut s = String::new();
        if file == 0 {
            for name in ["E", "F"] {
                s += &format!("#[derive(Debug)]\npub enum {name} {{\n    U,\n    T(i32),\n");
                for (v, (_, variant)) in VARIANTS.iter().enumerate().filter(|(_, v)| v.0 == name) {
                    s += &format!("    /// Has fields.\n    {variant} {{\n");
                    for f in self.variants[v].fields(version) {
                        s += &format!("        {}: i32,\n", NAMES[*f]);
                    }
                    s += "    },\n";
                }
                s += "}\n\n";
            }
        } else {
            s += "use crate::model::{E, F};\n";
        }
        for (i, u) in self.uses.iter().enumerate() {
            if self.file_of(u) == file && (u.by == BASE || u.by & version != 0) {
                s.push('\n');
                s += &self.render_use(i, u, version);
            }
        }
        s
    }

    fn render_use(&self, i: usize, u: &Use, version: Version) -> String {
        let (enum_name, variant) = VARIANTS[u.variant];
        let root = if self.two_files {
            "crate::model"
        } else {
            "crate"
        };
        let path = match u.place {
            Name | InnerMod => format!("{enum_name}::{variant}"),
            FullPath => format!("{root}::{enum_name}::{variant}"),
            UseVariant => variant.into(),
            UseEnumAs => format!("R::{variant}"),
            _ => format!("Self::{variant}"),
        };
        let keys = self.keys(u, version);
        let mut items: Vec<String> = keys
            .iter()
            .map(|k| match (u.shorthand, u.is_pattern()) {
                (true, _) => NAMES[*k].into(),
                (false, true) => format!("{}: _", NAMES[*k]),
                (false, false) => format!("{}: 1", NAMES[*k]),
            })
            .collect();
        if u.is_pattern() && u.dots {
            items.push("..".into());
        }
        let x = if items.is_empty() {
            format!("{path} {{}}")
        } else if u.multiline {
            // No comma may follow `..`.
            let end = if u.is_pattern() { "" } else { "," };
            format!(
                "{path} {{\n        {}{end}\n    }}",
                items.join(",\n        ")
            )
        } else {
            format!("{path} {{ {} }}", items.join(", "))
        };
        let body = match u.form {
            Let => format!("let made = {x};\n    drop(made);"),
            Argument => format!("drop(Some({x}));"),
            InVec => format!("drop(vec![{x}]);"),
            Dbg => format!("drop(dbg!({x}));"),
            Match => format!("match e {{\n        {x} => {{}}\n        _ => {{}}\n    }}"),
            IfLet => format!("if let {x} = e {{\n        drop(1);\n    }}"),
            LetElse => format!("let {x} = e else {{ return }};"),
            Matches => format!("drop(matches!(e, {x}));"),
            VecMatches => format!("drop(vec![matches!(e, {x})]);"),
        };
        let params = if u.is_pattern() {
            let ty = if u.place.in_impl() { "Self" } else { enum_name };
            format!("e: &{ty}")
        } else if u.shorthand {
            let params: Vec<_> = keys.iter().map(|k| format!("{}: i32", NAMES[*k])).collect();
            params.join(", ")
        } else {
            String::new()
        };
        let import = match u.place {
            UseVariant => format!("    use {root}::{enum_name}::{variant};\n"),
            UseEnumAs => format!("    use {root}::{enum_name} as R;\n"),
            _ => String::new(),
        };
        let function = format!("pub fn f{i}({params}) {{\n{import}    {body}\n}}\n");
        let trait_impl = |ty: &str| {
            let function = function.trim_start_matches("pub ");
            format!(
                "pub trait Make{i} {{\n    fn f{i}({params});\n}}\n\nimpl Make{i} for {ty} {{\n{function}}}\n"
            )
        };
        match u.place {
            InnerMod => format!("pub mod m{i} {{\nuse super::*;\n\n{function}}}\n"),
            Impl => format!("impl {enum_name} {{\n{function}}}\n"),
            TraitImpl => trait_impl(enum_name),
            AliasImpl => {
                format!("pub type A{i} = {enum_name};\n\nimpl A{i} {{\n{function}}}\n")
            }
            OutsideImpl => trait_impl("outside::Outside"),
            _ => function,
        }
    }

    /// The findings of this check on a merge of `ours` and `theirs`.
    fn findings(&self, ours: Version, theirs: Version) -> Vec<Finding> {
        let files: Vec<_> = (0..self.paths().len())
            .map(|i| [BASE, ours, theirs, ours | theirs].map(|v| self.render(v, i)))
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(self.paths())
            .map(|([base, ours, theirs, merged], path)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let mut found = check_merge(&versions);
        found.retain(|f| f.kind == FindingKind::MissingField);
        // A stale pattern has a check of its own, which may miss one but must
        // not report one that compiles.
        for f in found.iter().filter(|f| of_pattern(f)) {
            let real = ours | theirs == MERGED
                && self.uses.iter().any(|u| {
                    let (name, variant) = VARIANTS[u.variant];
                    matches!(u.form, Match | IfLet | LetElse | Matches)
                        && !self.fits(u, u.variant)
                        && f.symbol == format!("{name}::{variant}")
                        && f.path.as_deref() == Some(self.paths()[self.file_of(u)])
                });
            assert!(real, "{f:?}\n{self}");
        }
        found.retain(|f| !of_pattern(f));
        if let [f] = versions[..] {
            let mut alone = check(rust(), f.base, f.ours, f.theirs, f.merged);
            alone.retain(|f| f.kind == FindingKind::MissingField && !of_pattern(f));
            for a in &mut alone {
                a.path = Some(f.path.into());
            }
            assert_eq!(alone, found, "`check` and `check_merge` differ\n{self}");
        }
        found
    }
}

impl std::fmt::Display for Case {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, path) in self.paths().iter().enumerate() {
            let labels = ["base", "ours", "theirs", "merged"];
            for (label, v) in labels.iter().zip([BASE, OURS, THEIRS, MERGED]) {
                writeln!(f, "--- {path} {label}\n{}", self.render(v, i))?;
            }
        }
        Ok(())
    }
}

/// Whether `f` is about a pattern, not a literal.
fn of_pattern(f: &Finding) -> bool {
    f.message.contains(" added the pattern `")
}

fn rust() -> Language {
    Language::from_path(Path::new("a.rs")).unwrap()
}

/// The shapes that look broken and are not to be reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Near {
    /// A pattern with `..`.
    Dots,
    /// A literal with every field, in another order.
    Reordered,
    /// The literal would be broken if it were of `E::V`, but is of `F::V`.
    OtherEnum,
    /// A `Self::V` whose enum can't be told.
    UnknownSelf,
}

// ---------------------------------------------------------------- Generator

/// How many fields a side adds and removes; (0, 0) reorders them.
fn changes() -> impl Strategy<Value = (usize, usize)> {
    prop_oneof![
        4 => Just((1, 0)),
        1 => Just((2, 0)),
        3 => Just((0, 1)),
        1 => Just((1, 1)),
        2 => Just((0, 0)),
    ]
}

/// `old`, with fields added from `spare` and removed.
fn change(old: &[usize], spare: &[usize], (add, remove): (usize, usize), at: usize) -> Fields {
    let mut new = old.to_vec();
    if (add, remove) == (0, 0) {
        new.reverse();
    }
    for _ in 0..remove.min(old.len()) {
        new.remove(at % new.len());
    }
    for name in &spare[..add] {
        new.insert(at % (new.len() + 1), *name);
    }
    new
}

fn sides() -> impl Strategy<Value = Version> {
    select(vec![OURS, THEIRS])
}

fn variants() -> impl Strategy<Value = [Variant; 3]> {
    let one = |by: BoxedStrategy<Version>| {
        let names: Vec<usize> = (0..NAMES.len()).collect();
        let names = Just(names).prop_shuffle();
        (names, 0usize..6, changes(), any::<usize>(), by)
    };
    let maybe = || prop_oneof![3 => Just(BASE), 1 => sides()].boxed();
    (one(sides().boxed()), one(maybe()), one(maybe())).prop_map(|(ev, ew, fv)| {
        let shared = (ev.0.clone(), ev.1);
        [ev, ew, (shared.0, shared.1, fv.2, fv.3, fv.4)].map(|(names, len, how, at, by)| {
            let (old, spare) = names.split_at(len);
            Variant {
                old: old.to_vec(),
                new: change(old, spare, how, at),
                by,
            }
        })
    })
}

fn uses() -> impl Strategy<Value = Use> {
    let place = prop_oneof![
        7 => select(TOLD.to_vec()),
        2 => select(vec![AliasImpl, OutsideImpl]),
    ];
    let form = prop_oneof![
        6 => select(vec![Let, Argument, InVec]),
        1 => Just(Dbg),
        4 => select(PATTERNS.to_vec()),
    ];
    (
        prop_oneof![1 => Just(BASE), 5 => sides()],
        prop_oneof![5 => Just(0usize), 2 => Just(1), 3 => Just(2)],
        (place, form),
        any::<[u8; 8]>(),
        (prop::bool::weighted(0.75), any::<u8>()),
        (any::<bool>(), any::<bool>()),
        prop::bool::weighted(0.25),
        any::<bool>(),
    )
        .prop_map(
            |(
                by,
                variant,
                (place, form),
                order,
                (dots, mask),
                (shorthand, multiline),
                adapted,
                in_use_file,
            )| Use {
                by,
                variant,
                place,
                form,
                order,
                dots,
                mask,
                shorthand,
                multiline,
                adapted,
                in_use_file,
            },
        )
}

fn cases() -> impl Strategy<Value = Case> {
    (
        variants(),
        prop::collection::vec(uses(), 1..6),
        any::<bool>(),
    )
        .prop_map(|(variants, uses, two_files)| Case {
            variants,
            uses,
            two_files,
        })
}

// -------------------------------------------------------------------- Tests

/// `f` as the same merge with ours and theirs swapped reports it.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(|s| match s {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    });
    let words: Vec<&str> = f
        .message
        .split(' ')
        .map(|w| match w {
            "ours" => "theirs",
            "theirs" => "ours",
            w => w,
        })
        .collect();
    f.message = words.join(" ");
    f
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn exactly_the_stale_literals_are_reported(c in cases()) {
        // A syntax error would silence the check.
        for i in 0..c.paths().len() {
            for v in [BASE, OURS, THEIRS, MERGED] {
                prop_assert!(parse_entities(rust(), &c.render(v, i)).is_ok(), "{}", c);
            }
        }
        let mut found = c.findings(OURS, THEIRS);
        found.sort_by(|a, b| (&a.path, &a.symbol).cmp(&(&b.path, &b.symbol)));
        // One finding per file and variant; the message counts the literals.
        let expected = c.expected();
        prop_assert_eq!(found.len(), expected.len(), "want {:?}\n{:#?}\n{}", expected, found, c);
        for (f, ((path, v), n)) in found.iter().zip(&expected) {
            let variant = &c.variants[*v];
            let symbol = format!("{}::{}", VARIANTS[*v].0, VARIANTS[*v].1);
            let side = if variant.by == OURS { MergeSide::Ours } else { MergeSide::Theirs };
            let changed = (0..NAMES.len())
                .filter(|n| variant.old.contains(n) != variant.new.contains(n));
            prop_assert!(
                f.path.as_deref() == Some(*path)
                    && f.symbol == symbol
                    && f.side == Some(side)
                    && f.message.contains(&format!("added {n} `{symbol}` literal"))
                    && changed.clone().all(|n| f.message.contains(&format!("`{}`", NAMES[n]))),
                "want {:?}\n{:#?}\n{}", expected, found, c
            );
        }
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        for (ours, theirs) in [(OURS, BASE), (THEIRS, BASE), (BASE, OURS), (BASE, THEIRS)] {
            let found = c.findings(ours, theirs);
            prop_assert!(found.is_empty(), "{ours} into {theirs}: {found:#?}\n{c}");
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let found: Vec<_> = c.findings(OURS, THEIRS).into_iter().map(swapped).collect();
        prop_assert_eq!(found, c.findings(THEIRS, OURS), "{}", c);
    }
}

#[test]
fn generator_reaches_every_kind_of_case() {
    const SAMPLE: usize = 512;
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let (mut broken, mut near) = (0, 0);
    // Broken literals that lack an added field, and that name a removed one.
    let (mut lacks, mut names_removed) = (0, 0);
    // Where the broken literals are.
    let mut places: BTreeMap<Place, usize> = BTreeMap::new();
    let mut forms: BTreeMap<Form, usize> = BTreeMap::new();
    let mut files: BTreeMap<&str, usize> = BTreeMap::new();
    // Near misses in cases without a finding.
    let mut kinds: BTreeMap<Near, usize> = BTreeMap::new();
    for _ in 0..SAMPLE {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        for u in c.uses.iter().filter(|u| c.broken(u)) {
            let keys = c.keys(u, MERGED);
            let fields = c.variants[u.variant].fields(MERGED);
            lacks += usize::from(fields.iter().any(|f| !keys.contains(f)));
            names_removed += usize::from(keys.iter().any(|k| !fields.contains(k)));
            *places.entry(u.place).or_default() += 1;
            *forms.entry(u.form).or_default() += 1;
            *files.entry(c.paths()[c.file_of(u)]).or_default() += 1;
        }
        if !c.expected().is_empty() {
            broken += 1;
            continue;
        }
        let missed: BTreeSet<Near> = c.uses.iter().filter_map(|u| c.near_miss(u)).collect();
        near += usize::from(!missed.is_empty());
        for kind in missed {
            *kinds.entry(kind).or_default() += 1;
        }
    }
    let seen = format!(
        "broken {broken}, near misses {near} {kinds:?}, lacks {lacks}, names removed \
         {names_removed}, places {places:?}, forms {forms:?}, files {files:?}"
    );
    eprintln!("{seen}");
    assert!(broken * 10 >= SAMPLE && near * 10 >= SAMPLE, "{seen}");
    assert!(lacks >= 20 && names_removed >= 20, "{seen}");
    let reached = |n: Option<&usize>| n.is_some_and(|n| *n >= 5);
    assert!(TOLD.iter().all(|p| reached(places.get(p))), "{seen}");
    assert!(
        [Let, Argument, InVec].iter().all(|f| reached(forms.get(f))),
        "{seen}"
    );
    assert!(files.len() == 3 && files.values().all(|n| *n >= 5), "{seen}");
    let all = [
        Near::Dots,
        Near::Reordered,
        Near::OtherEnum,
        Near::UnknownSelf,
    ];
    assert!(all.iter().all(|k| reached(kinds.get(k))), "{seen}");
}
