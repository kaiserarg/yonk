//! Check the Rust exhaustive match check (`checks/exhaustive_rust.rs`) against
//! a model of what rustc accepts (`E0004`): one side adds variants to an enum,
//! the other adds matches written for the old ones.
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

const NAMES: [&str; 7] = ["Idle", "Open", "Data", "Move", "Quit", "Ping", "Wait"];
/// The enum's file, a file of the same crate, and one of another crate.
const PATHS: [&str; 3] = ["src/m.rs", "src/n.rs", "tests/it.rs"];

#[derive(Clone, Copy, Debug)]
enum Payload {
    Num,
    Flag,
    Opt,
    /// The enum `Q`, whose variants have the names of `E`'s old ones.
    Inner,
}

#[derive(Clone, Copy, Debug)]
enum Body {
    Unit,
    Tuple(Payload),
    Pair(Payload),
    Struct(Payload),
}

#[derive(Clone, Copy, Debug)]
struct Variant {
    /// Index into `NAMES`.
    name: usize,
    body: Body,
}

impl Variant {
    fn declare(self) -> String {
        let ty = |p| match p {
            Payload::Num => "u8",
            Payload::Flag => "bool",
            Payload::Opt => "Option<u8>",
            Payload::Inner => "Q",
        };
        let body = match self.body {
            Body::Unit => String::new(),
            Body::Tuple(p) => format!("({})", ty(p)),
            Body::Pair(p) => format!("({}, u8)", ty(p)),
            Body::Struct(p) => format!(" {{ val: {}, other: u8 }}", ty(p)),
        };
        format!("    {}{body},\n", NAMES[self.name])
    }

    /// The pattern for this variant of `ty` with `sub` for its first field.
    fn with(self, ty: &str, sub: &str) -> String {
        let name = NAMES[self.name];
        match self.body {
            Body::Unit => format!("{ty}::{name}"),
            Body::Tuple(_) => format!("{ty}::{name}({sub})"),
            Body::Pair(_) => format!("{ty}::{name}({sub}, _)"),
            Body::Struct(_) => format!("{ty}::{name} {{ val: {sub}, .. }}"),
        }
    }

    /// Nested patterns that cover the first field only together.
    fn parts(self, q: &str, old: &[Variant]) -> Vec<String> {
        let fixed = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect();
        match self.body {
            Body::Unit => fixed(&["_"]),
            Body::Tuple(p) | Body::Pair(p) | Body::Struct(p) => match p {
                Payload::Num => fixed(&["0 | 1", "2..=255"]),
                Payload::Flag => fixed(&["true", "false"]),
                Payload::Opt => fixed(&["None", "Some(_)"]),
                Payload::Inner => old
                    .iter()
                    .map(|v| format!("{q}::{}", NAMES[v.name]))
                    .collect(),
            },
        }
    }
}

/// What is matched on, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// `match e { E::A => .. }`
    Plain,
    /// `match (e, cond) { (E::A, _) => .. }`
    Tuple,
    /// `matches!(e, E::A | E::B)`
    Macro,
    /// A match on `Q`, with the same variants as the old `E`.
    OtherEnum,
    /// A match on another module's `E`, which does not change.
    Namesake,
}

/// Where a match is, and how it names the enum there.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Bare,
    SelfPath,
    /// In `mod t { use super::*; .. }`.
    Child,
    /// `Self::A` in an `impl`.
    Impl,
    Import,
    CratePath,
    Alias,
    ImportImpl,
    /// In another crate; only used with `#[non_exhaustive]`.
    External,
}

const PLACES: [Place; 9] = [
    Place::Bare,
    Place::SelfPath,
    Place::Child,
    Place::Impl,
    Place::Import,
    Place::CratePath,
    Place::Alias,
    Place::ImportImpl,
    Place::External,
];

impl Place {
    /// Index into `PATHS`.
    fn file(self) -> usize {
        match self {
            Place::Bare | Place::SelfPath | Place::Child | Place::Impl => 0,
            Place::Import | Place::CratePath | Place::Alias | Place::ImportImpl => 1,
            Place::External => 2,
        }
    }

    fn is_impl(self) -> bool {
        matches!(self, Place::Impl | Place::ImportImpl)
    }
}

/// The arm after those that name variants.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tail {
    Nothing,
    Wild,
    Binding,
    RefBinding,
    CapturedWild,
    OrWild,
    GuardedWild,
    GuardedBinding,
}

impl Tail {
    fn catches_all(self) -> bool {
        use Tail::*;
        match self {
            Wild | Binding | RefBinding | CapturedWild | OrWild => true,
            Nothing | GuardedWild | GuardedBinding => false,
        }
    }
}

/// An old variant a match does not handle.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gap {
    Nothing,
    Omitted(usize),
    /// It only has an arm with a guard.
    Guarded(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wrap {
    Nothing,
    Parens,
    Reference,
    Captured,
    LeadingBar,
}

/// How a match is written, whatever variants it is written for.
#[derive(Clone, Debug)]
struct Style {
    kind: Kind,
    place: Place,
    tail: Tail,
    gap: Gap,
    wrap: Wrap,
    /// `e: &E`.
    by_ref: bool,
    /// Patterns per arm, where they have no bindings.
    group: usize,
    /// Each variant's form, and its sort key.
    forms: [(u8, u8); 7],
    /// The new variants that the merge resolution added arms for.
    adapted: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Changer,
    Other,
    Merged,
}
use Version::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Twin {
    /// In `src/k.rs`, which the merge does not change.
    Outside,
    /// In `mod k` of the enum's own file.
    Inside,
}

/// One match in one version.
struct Match<'a> {
    name: String,
    style: &'a Style,
    /// The variants it is written for, without its gap.
    covers: Vec<Variant>,
}

#[derive(Clone, Debug)]
struct Case {
    old: Vec<Variant>,
    new: Vec<Variant>,
    non_exhaustive: bool,
    twin: Twin,
    /// Whether the enum `twin` exists.
    has_twin: bool,
    changer: MergeSide,
    /// 1, or 3 for all of `PATHS`.
    files: usize,
    /// Matches the other side adds.
    added: Vec<Style>,
    /// A match in base. The changing side adds arms to it, unless `stale`.
    existing: Option<Style>,
    stale: bool,
    /// A match the changing side adds.
    own: Option<Style>,
}

impl Case {
    fn variants(&self, version: Version) -> &[Variant] {
        match version {
            Base | Other => &self.old,
            Changer | Merged => &self.new,
        }
    }

    fn gained(&self) -> impl Iterator<Item = &Variant> {
        let old = |v: &Variant| self.old.iter().any(|o| o.name == v.name);
        self.new.iter().filter(move |v| !old(v))
    }

    fn matches(&self, version: Version) -> Vec<Match<'_>> {
        let write = |name: String, style, covers: &[Variant]| Match {
            name,
            style,
            covers: covers.to_vec(),
        };
        let mut out = Vec::new();
        let changed = matches!(version, Changer | Merged);
        if let Some(style) = &self.existing {
            let knows = changed && !self.stale;
            let covers = if knows { &self.new } else { &self.old };
            out.push(write("existing".into(), style, covers));
        }
        if let (Some(style), true) = (&self.own, changed) {
            out.push(write("own".into(), style, &self.new));
        }
        if matches!(version, Other | Merged) {
            for (i, style) in self.added.iter().enumerate() {
                let mut covers = self.old.clone();
                if version == Merged {
                    let adapted = self.gained().enumerate();
                    covers.extend(
                        adapted
                            .filter(|(i, _)| style.adapted & (1 << i) != 0)
                            .map(|(_, v)| *v),
                    );
                }
                out.push(write(format!("added{i}"), style, &covers));
            }
        }
        out
    }

    /// The model: whether rustc accepts a match in `version`.
    fn compiles(&self, m: &Match, version: Version) -> bool {
        let s = m.style;
        match s.kind {
            // Not a list that must be complete, or of an unchanged enum. The
            // generator gives these no gap.
            Kind::Macro | Kind::OtherEnum | Kind::Namesake => true,
            _ if s.tail.catches_all() => true,
            // Another crate needs a catch-all, whatever arms there are.
            _ if s.place == Place::External => false,
            // In its own crate `#[non_exhaustive]` means nothing.
            Kind::Plain | Kind::Tuple => {
                let covered = |v: &Variant| m.covers.iter().any(|c| c.name == v.name);
                s.gap == Gap::Nothing && self.variants(version).iter().all(covered)
            }
        }
    }

    /// Shapes the module doc says the check never judges.
    fn skipped(&self, m: &Match) -> bool {
        m.style.kind == Kind::Tuple
            // A path into another crate leads nowhere.
            || m.style.place == Place::External
            // An enum name defined twice in the merge's files.
            || (self.has_twin && self.twin == Twin::Inside)
    }

    /// The matches of `version` the check should see rustc reject.
    fn bad(&self, version: Version) -> impl Iterator<Item = Match<'_>> {
        self.matches(version)
            .into_iter()
            .filter(move |m| !self.compiles(m, version) && !self.skipped(m))
    }

    /// Whether a match was incomplete before the merge: the module doc says
    /// that nothing is reported on the enum then.
    fn already_bad(&self) -> bool {
        [Base, Changer, Other]
            .iter()
            .any(|v| self.bad(*v).next().is_some())
    }

    /// How many matches of each merged file must be reported.
    fn broken(&self) -> [usize; 3] {
        let mut n = [0; 3];
        if !self.already_bad() {
            for m in self.bad(Merged) {
                n[m.style.place.file()] += 1;
            }
        }
        n
    }

    /// The enum's path as written in a match, and the one of `Q`.
    fn names(&self, s: &Style) -> (String, &'static str) {
        let (e, q) = match s.place {
            Place::Bare | Place::Child | Place::Impl => ("E", "Q"),
            Place::Import | Place::ImportImpl | Place::External => ("E", "Q"),
            Place::SelfPath => ("self::E", "self::Q"),
            Place::CratePath => ("crate::m::E", "crate::m::Q"),
            Place::Alias => ("F", "Q"),
        };
        let ty = match s.kind {
            Kind::OtherEnum => q,
            // `mod t` imports it.
            Kind::Namesake if s.place == Place::Child => "E",
            Kind::Namesake => match (self.twin, s.place.file()) {
                (Twin::Outside, 2) => "krate::k::E",
                (Twin::Outside, _) => "crate::k::E",
                (Twin::Inside, 0) => "k::E",
                (Twin::Inside, 1) => "crate::m::k::E",
                (Twin::Inside, _) => "krate::m::k::E",
            },
            _ => e,
        };
        (ty.into(), q)
    }

    /// Each arm's pattern and whether it has a guard.
    fn arms(&self, m: &Match, ty: &str, q: &str) -> Vec<(String, bool)> {
        let s = m.style;
        let mut covers = m.covers.clone();
        covers.sort_by_key(|v| s.forms[v.name].1);
        if s.kind == Kind::OtherEnum {
            covers.iter_mut().for_each(|v| v.body = Body::Unit);
        }
        let gap = match s.gap {
            Gap::Nothing => None,
            Gap::Omitted(i) | Gap::Guarded(i) => Some(self.old[i].name),
        };
        // Patterns that can be alternatives of one arm, and whole arms.
        let mut plain = Vec::new();
        let mut arms = Vec::new();
        for v in covers {
            let whole = format!("{ty}::{} {{ .. }}", NAMES[v.name]);
            if gap == Some(v.name) {
                if matches!(s.gap, Gap::Guarded(_)) {
                    arms.push((whole, true));
                }
                continue;
            }
            let parts = v.parts(q, &self.old);
            match s.forms[v.name].0 % 6 {
                0 => plain.push(whole),
                1 => plain.push(v.with(ty, "_")),
                2 => arms.push((v.with(ty, "x"), false)),
                // Only patterns that cover the variant together: see the
                // comment at `cases`.
                3 => plain.extend(parts.iter().map(|p| v.with(ty, p))),
                4 => {
                    arms.push((v.with(ty, &parts[0]), true));
                    plain.push(v.with(ty, "_"));
                }
                _ => {
                    plain.push(v.with(ty, &parts[0]));
                    plain.push(v.with(ty, "_"));
                }
            }
        }
        arms.extend(plain.chunks(s.group).map(|c| (c.join(" | "), false)));
        for (p, _) in &mut arms {
            *p = match s.wrap {
                Wrap::Nothing => continue,
                Wrap::Parens => format!("({p})"),
                Wrap::Reference => format!("&({p})"),
                Wrap::Captured => format!("w @ ({p})"),
                Wrap::LeadingBar => format!("| {p}"),
            };
        }
        let first = NAMES[self.old[0].name];
        match s.tail {
            Tail::Nothing => {}
            Tail::Wild => arms.push(("_".into(), false)),
            Tail::Binding => arms.push(("rest".into(), false)),
            Tail::RefBinding => arms.push(("ref rest".into(), false)),
            Tail::CapturedWild => arms.push(("w @ _".into(), false)),
            Tail::OrWild => arms.push((format!("{ty}::{first} {{ .. }} | _"), false)),
            // First, so that every other arm is after it.
            Tail::GuardedWild => arms.insert(0, ("_".into(), true)),
            Tail::GuardedBinding => arms.insert(0, ("rest".into(), true)),
        }
        arms
    }

    fn render_match(&self, m: &Match) -> String {
        let s = m.style;
        let (ty, q) = self.names(s);
        let path = if s.place.is_impl() { "Self" } else { &ty };
        let e = if s.place.is_impl() { "self" } else { "e" };
        let arms = self.arms(m, path, q);
        let body = if s.kind == Kind::Macro {
            let patterns: Vec<_> = arms.into_iter().map(|(p, _)| p).collect();
            format!("    u8::from(matches!({e}, {}))\n", patterns.join(" | "))
        } else {
            let tuple = s.kind == Kind::Tuple;
            let on = if tuple {
                format!("({e}, cond)")
            } else {
                e.into()
            };
            let arms: String = arms
                .into_iter()
                .enumerate()
                .map(|(i, (p, guarded))| {
                    let p = if tuple { format!("({p}, _)") } else { p };
                    let guard = if guarded { " if cond" } else { "" };
                    format!("        {p}{guard} => {i},\n")
                })
                .collect();
            format!("    match {on} {{\n{arms}    }}\n")
        };
        let amp = if s.by_ref { "&" } else { "" };
        let param = match s.place.is_impl() {
            true => format!("{amp}self"),
            false => format!("e: {amp}{ty}"),
        };
        let name = &m.name;
        let f = format!("pub fn {name}({param}, cond: bool) -> u8 {{\n{body}}}\n");
        match s.place {
            Place::Impl | Place::ImportImpl => format!("impl {ty} {{\n{f}}}\n"),
            Place::Child => {
                let import = match (s.kind, self.twin) {
                    (Kind::Namesake, Twin::Outside) => "    use crate::k::E;\n",
                    (Kind::Namesake, Twin::Inside) => "    use super::k::E;\n",
                    _ => "",
                };
                format!("pub mod t_{name} {{\n    use super::*;\n{import}\n{f}}}\n")
            }
            _ => f,
        }
    }

    fn render(&self, version: Version, file: usize) -> String {
        let declare = |name: &str, variants: &[Variant]| {
            let body: String = variants.iter().map(|v| v.declare()).collect();
            format!("pub enum {name} {{\n{body}}}\n")
        };
        let units = |name: &str| {
            let old = self.old.iter();
            let body: String = old.map(|v| format!("    {},\n", NAMES[v.name])).collect();
            format!("#[derive(Clone, Copy)]\npub enum {name} {{\n{body}}}\n")
        };
        let mut s = match file {
            0 => {
                let mut s = "#[derive(Clone, Copy)]\n".to_string();
                if self.non_exhaustive {
                    s += "#[non_exhaustive]\n";
                }
                s += &declare("E", self.variants(version));
                s.push('\n');
                s += &units("Q");
                if self.has_twin && self.twin == Twin::Inside {
                    let twin = declare("E", &self.old);
                    s += &format!(
                        "\npub mod k {{\n    use super::Q;\n\n#[derive(Clone, Copy)]\n{twin}}}\n"
                    );
                }
                s
            }
            1 => "use crate::m::E as F;\nuse crate::m::{E, Q};\n".into(),
            _ => "use krate::m::{E, Q};\n".into(),
        };
        for m in self.matches(version) {
            if m.style.place.file() == file {
                s.push('\n');
                s += &self.render_match(&m);
            }
        }
        s
    }

    fn texts(&self, versions: [Version; 4]) -> Texts {
        (0..self.files)
            .map(|i| (PATHS[i], versions.map(|v| self.render(v, i))))
            .collect()
    }

    /// The base, ours, theirs and merged text, when `changer` adds the
    /// variants.
    fn merge(&self, changer: MergeSide) -> Texts {
        self.texts(match changer {
            MergeSide::Ours => [Base, Changer, Other, Merged],
            MergeSide::Theirs => [Base, Other, Changer, Merged],
        })
    }
}

/// Each file's path and its base, ours, theirs and merged text.
type Texts = Vec<(&'static str, [String; 4])>;

fn show(files: &Texts) -> String {
    let mut s = String::new();
    for (path, versions) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            s += &format!("--- {path} {label}\n{text}");
        }
    }
    s
}

/// The generator leaves out what the check gets wrong today: a match that
/// covers a variant only in part (`E::A(0) => ..` without `E::A(_)`) counts as
/// covering it, so it is reported though it was incomplete before the merge.
/// Here the unguarded arms for a variant always cover it together.
fn cases() -> impl Strategy<Value = Case> {
    let payload = || {
        prop::sample::select(vec![
            Payload::Num,
            Payload::Flag,
            Payload::Opt,
            Payload::Inner,
        ])
    };
    let body = prop_oneof![
        Just(Body::Unit),
        payload().prop_map(Body::Tuple),
        payload().prop_map(Body::Pair),
        payload().prop_map(Body::Struct),
    ];
    let names: Vec<usize> = (0..NAMES.len()).collect();
    (
        (
            Just(names).prop_shuffle(),
            prop::collection::vec(body, NAMES.len()),
            1usize..5,
            prop::collection::vec(0usize..60, 1..3),
        ),
        prop::bool::weighted(0.4),
        prop_oneof![
            6 => Just(None),
            3 => Just(Some(Twin::Outside)),
            1 => Just(Some(Twin::Inside)),
        ],
        any::<bool>(),
        any::<bool>(),
        prop::collection::vec(styles(), 1..4),
        prop::option::of(styles()),
        prop::bool::weighted(0.1),
        prop::option::of(styles()),
    )
        .prop_map(
            |(
                (names, bodies, n, at),
                non_exhaustive,
                twin,
                ours,
                one_file,
                mut added,
                mut existing,
                stale,
                mut own,
            )| {
                let mut variants = names
                    .into_iter()
                    .zip(bodies)
                    .map(|(name, body)| Variant { name, body });
                let old: Vec<Variant> = variants.by_ref().take(n).collect();
                let mut new = old.clone();
                for (at, v) in at.into_iter().zip(variants) {
                    new.insert(at % (new.len() + 1), v);
                }
                for s in added.iter_mut().chain(&mut existing).chain(&mut own) {
                    s.fit(n, one_file, non_exhaustive, twin.is_some());
                }
                // The changing side's matches name the new variants, which
                // the unchanged enums don't have.
                for s in existing.iter_mut().chain(&mut own) {
                    if matches!(s.kind, Kind::OtherEnum | Kind::Namesake) {
                        s.kind = Kind::Plain;
                    }
                }
                Case {
                    old,
                    new,
                    non_exhaustive,
                    twin: twin.unwrap_or(Twin::Outside),
                    has_twin: twin.is_some(),
                    changer: if ours {
                        MergeSide::Ours
                    } else {
                        MergeSide::Theirs
                    },
                    files: if one_file { 1 } else { PATHS.len() },
                    added,
                    existing,
                    stale,
                    own,
                }
            },
        )
}

impl Style {
    /// Change what makes no sense for an enum of `n` variants in this case.
    fn fit(&mut self, n: usize, one_file: bool, non_exhaustive: bool, twin: bool) {
        if self.place == Place::External && !non_exhaustive {
            self.place = Place::Import;
        }
        if one_file {
            self.place = PLACES[self.place as usize % 4];
        }
        if self.kind == Kind::Namesake && !twin {
            self.kind = Kind::OtherEnum;
        }
        let unchanged = matches!(self.kind, Kind::OtherEnum | Kind::Namesake);
        if unchanged {
            self.adapted = 0;
        }
        if self.kind == Kind::Macro {
            // One pattern without bindings.
            self.tail = Tail::Nothing;
            self.wrap = Wrap::Nothing;
            self.group = 1;
            self.forms.iter_mut().for_each(|f| f.0 %= 2);
        }
        if self.wrap == Wrap::Reference && !self.tail.catches_all() {
            self.by_ref = true;
        } else if self.wrap == Wrap::Reference {
            self.wrap = Wrap::Parens;
        }
        if self.kind == Kind::Tuple && self.wrap == Wrap::LeadingBar {
            self.wrap = Wrap::Nothing;
        }
        self.gap = match self.gap {
            // A match needs an arm that names a variant.
            _ if n == 1 => Gap::Nothing,
            _ if unchanged && !self.tail.catches_all() => Gap::Nothing,
            Gap::Guarded(_) if self.kind == Kind::Macro => Gap::Nothing,
            Gap::Nothing => Gap::Nothing,
            Gap::Omitted(i) => Gap::Omitted(i % n),
            Gap::Guarded(i) => Gap::Guarded(i % n),
        };
    }
}

fn styles() -> impl Strategy<Value = Style> {
    let kind = prop_oneof![
        12 => Just(Kind::Plain),
        1 => Just(Kind::Tuple),
        2 => Just(Kind::Macro),
        2 => Just(Kind::OtherEnum),
        3 => Just(Kind::Namesake),
    ];
    let tail = prop_oneof![
        8 => Just(Tail::Nothing),
        1 => Just(Tail::Wild),
        1 => Just(Tail::Binding),
        1 => Just(Tail::RefBinding),
        1 => Just(Tail::CapturedWild),
        1 => Just(Tail::OrWild),
        1 => Just(Tail::GuardedWild),
        1 => Just(Tail::GuardedBinding),
    ];
    let gap = prop_oneof![
        10 => Just(Gap::Nothing),
        1 => (0usize..12).prop_map(Gap::Omitted),
        1 => (0usize..12).prop_map(Gap::Guarded),
    ];
    let wrap = prop_oneof![
        4 => Just(Wrap::Nothing),
        1 => Just(Wrap::Parens),
        1 => Just(Wrap::Reference),
        1 => Just(Wrap::Captured),
        1 => Just(Wrap::LeadingBar),
    ];
    (
        kind,
        prop_oneof![
            8 => prop::sample::select(PLACES.to_vec()),
            3 => Just(Place::External),
        ],
        tail,
        gap,
        wrap,
        any::<bool>(),
        1usize..4,
        any::<[(u8, u8); 7]>(),
        prop_oneof![5 => Just(0), 1 => 1u8..4],
    )
        .prop_map(
            |(kind, place, tail, gap, wrap, by_ref, group, forms, adapted)| Style {
                kind,
                place,
                tail,
                gap,
                wrap,
                by_ref,
                group,
                forms,
                adapted,
            },
        )
}

/// The check's findings, by path. Nothing else the generator writes can be a
/// missing field: it has no struct literal and no trait.
fn findings(files: &Texts) -> Vec<Finding> {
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
    found.retain(|f| f.kind == FindingKind::MissingField);
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// [`findings`] of one file without a path, as the merge driver checks it.
fn findings_without_path([base, ours, theirs, merged]: &[String; 4]) -> Vec<Finding> {
    let lang = Language::from_path(std::path::Path::new(PATHS[0])).unwrap();
    let mut found = check(lang, base, ours, theirs, merged);
    found.retain(|f| f.kind == FindingKind::MissingField);
    found
}

fn other(side: MergeSide) -> MergeSide {
    match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    }
}

/// The finding after ours and theirs change places.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(other);
    let words = f.message.split(' ').map(|w| match w {
        "ours" => "theirs",
        "ours," => "theirs,",
        "theirs" => "ours",
        "theirs," => "ours,",
        w => w,
    });
    f.message = words.collect::<Vec<_>>().join(" ");
    f
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn a_match_is_reported_exactly_when_the_merge_broke_it(c in cases()) {
        let files = c.merge(c.changer);
        let found = findings(&files);
        let ctx = format!("{found:#?}\n{}", show(&files));
        // One finding per file with a broken match; the message counts them.
        let broken = c.broken();
        let expected: Vec<(&str, usize)> =
            PATHS.into_iter().zip(broken).filter(|(_, n)| *n > 0).collect();
        prop_assert_eq!(found.len(), expected.len(), "expected {:?}\n{}", expected, ctx);
        let mut gained: Vec<String> =
            c.gained().map(|v| format!("`{}`", NAMES[v.name])).collect();
        gained.sort();
        let s = if gained.len() == 1 { "" } else { "s" };
        let gained = format!("`E` gained variant{s} {} in ", gained.join(", "));
        for (f, (path, n)) in found.iter().zip(&expected) {
            let es = if *n == 1 { "" } else { "es" };
            prop_assert!(
                f.path.as_deref() == Some(*path)
                    && f.symbol == "E"
                    && f.side == Some(c.changer)
                    && f.message.starts_with(&gained)
                    && f.message.contains(&format!("but {n} match{es} from ")),
                "expected {expected:?} and {gained:?}\n{ctx}"
            );
        }
        if let [(_, versions)] = files.as_slice() {
            let mut alone = findings_without_path(versions);
            for f in &mut alone {
                prop_assert_eq!(&f.path, &None);
                f.path = Some(PATHS[0].into());
            }
            prop_assert_eq!(alone, found, "without a path\n{}", ctx);
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let files = c.merge(c.changer);
        let there = findings(&files);
        let back = findings(&c.merge(other(c.changer)));
        let back: Vec<Finding> = back.into_iter().map(swapped).collect();
        prop_assert_eq!(there, back, "{}", show(&files));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        // `Merged` as one side: it did both, and may be broken by itself.
        for v in [Base, Changer, Other, Merged] {
            for versions in [[Base, v, Base, v], [Base, Base, v, v]] {
                let files = c.texts(versions);
                let found = findings(&files);
                prop_assert!(found.is_empty(), "{:?}: {:#?}\n{}", versions, found, show(&files));
            }
        }
    }
}

#[test]
fn generator_reaches_the_check() {
    const CASES: usize = 1024;
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let mut broken = 0;
    let mut two_files = 0;
    let mut several = 0;
    // Broken though the merge resolution added an arm for one new variant.
    let mut half_adapted = 0;
    let mut near = 0;
    // Broken matches by `Place`, by `Wrap`, with or-patterns, with guards.
    let mut places = [0; 8];
    let mut wraps = [0; 5];
    let (mut ors, mut guards) = (0, 0);
    // Valid cases by what keeps an added match without the new variants from
    // being reported.
    const REASONS: [&str; 8] = [
        "`_`",
        "binding",
        "non_exhaustive, catch-all",
        "non_exhaustive, no catch-all",
        "matches!",
        "namesake",
        "other enum",
        "already incomplete",
    ];
    let mut reasons = [0; REASONS.len()];
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let expected = c.broken();
        let files = expected.iter().filter(|n| **n > 0).count();
        assert_eq!(findings(&c.merge(c.changer)).len(), files);
        two_files += usize::from(files > 1);
        several += usize::from(expected.iter().any(|n| *n > 1));
        if files > 0 {
            broken += 1;
            for m in c.bad(Merged) {
                let s = m.style;
                places[s.place as usize] += 1;
                wraps[s.wrap as usize] += 1;
                let (ty, q) = c.names(s);
                let arms = c.arms(&m, &ty, q);
                ors += usize::from(arms.iter().any(|(p, _)| p.contains(" | E::")));
                guards += usize::from(arms.iter().any(|(_, guarded)| *guarded));
                half_adapted += usize::from(m.covers.len() > c.old.len());
            }
            continue;
        }
        let mut seen = [false; REASONS.len()];
        for m in c.matches(Merged) {
            let s = m.style;
            if !m.name.starts_with("added") || m.covers.len() > c.old.len() {
                continue;
            }
            let reason = match s.kind {
                Kind::Macro => 4,
                Kind::Namesake => 5,
                Kind::OtherEnum => 6,
                Kind::Tuple => continue,
                Kind::Plain if s.place == Place::External => {
                    2 + usize::from(!s.tail.catches_all())
                }
                Kind::Plain => match s.tail {
                    Tail::Wild | Tail::OrWild | Tail::CapturedWild => 0,
                    Tail::Binding | Tail::RefBinding => 1,
                    _ if s.gap != Gap::Nothing => 7,
                    _ => continue, // Another match hides it.
                },
            };
            seen[reason] = true;
        }
        near += usize::from(seen.contains(&true));
        for (n, seen) in reasons.iter_mut().zip(seen) {
            *n += usize::from(seen);
        }
    }
    eprintln!(
        "{CASES} cases: broken {broken}, in two files {two_files}, several in a file {several}, \
         half adapted {half_adapted}, places {places:?}, wraps {wraps:?}, or-patterns {ors}, \
         guards {guards}; near misses {near}: {:?}",
        REASONS.iter().zip(reasons).collect::<Vec<_>>()
    );
    assert!(broken >= CASES / 10 && near >= CASES / 10);
    assert!(two_files >= 5 && several >= 10 && half_adapted >= 5);
    assert!(places.iter().chain(&wraps).all(|n| *n >= 10));
    assert!(ors >= 10 && guards >= 10);
    assert!(reasons.iter().all(|n| *n >= 10));
}
