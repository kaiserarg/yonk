//! Check the missing trait item check (`checks/impls_rust.rs`) against a model
//! of what rustc accepts (`E0046`): each side changes items of the traits, and
//! adds impls written for the items its own version has.
use proptest::{
    prelude::*,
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

const TRAITS: [&str; 2] = ["Shape", "Solid"];
/// The traits' file, and another one of the same crate.
const PATHS: [&str; 2] = ["src/m.rs", "src/n.rs"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum ItemKind {
    Fn,
    Type,
    Const,
}

/// What a trait may declare, in the order a message lists it. A function and
/// a type may share a name.
const SLOTS: [(ItemKind, &str); 7] = [
    (ItemKind::Fn, "area"),
    (ItemKind::Fn, "name"),
    (ItemKind::Fn, "r#type"),
    (ItemKind::Type, "Out"),
    (ItemKind::Type, "area"),
    (ItemKind::Const, "MAX"),
    (ItemKind::Const, "MIN"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    /// The two sides; `Case::a_is_ours` says which is which.
    A,
    B,
    Merged,
}
use Version::*;

/// How one version of a trait declares an item.
#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Absent,
    Required,
    Default,
    /// `where Self: Sized`, which the check leaves out.
    Sized,
    /// `#[cfg]`, which the check leaves out.
    Cfg,
}

#[derive(Clone, Copy, Debug)]
struct Item {
    base: State,
    change: Option<(Version, State)>,
}

impl Item {
    fn state(self, v: Version) -> State {
        match self.change {
            Some((side, state)) if v == side || v == Merged => state,
            _ => self.base,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TraitForm {
    Plain,
    Generic,
    /// `#[async_trait]` changes no items.
    Async,
    // The check judges no impl of these.
    Mock,
    Cfg,
    MacroBody,
}

#[derive(Clone, Debug)]
struct Trait {
    name: &'static str,
    /// By `SLOTS`.
    items: Vec<Item>,
    form: TraitForm,
    /// In `mod api`.
    inner: bool,
    /// Another trait of this name in `mod twin_*`, since this version. The
    /// check then judges neither.
    twin: Option<Version>,
}

impl Trait {
    fn judged(&self) -> bool {
        self.twin.is_none()
            && matches!(
                self.form,
                TraitForm::Plain | TraitForm::Generic | TraitForm::Async
            )
    }

    fn slots(&self, v: Version, wanted: impl Fn(State) -> bool) -> Vec<usize> {
        (0..SLOTS.len())
            .filter(|&i| wanted(self.items[i].state(v)))
            .collect()
    }

    fn declare(&self, v: Version) -> String {
        let (attr, generics) = match self.form {
            TraitForm::Generic => ("", "<X>"),
            TraitForm::Async => ("#[async_trait::async_trait]\n", ""),
            TraitForm::Mock => ("#[automock]\n", ""),
            TraitForm::Cfg => ("#[cfg(unix)]\n", ""),
            TraitForm::Plain | TraitForm::MacroBody => ("", ""),
        };
        let mut s = format!("{attr}pub trait {}{generics} {{\n", self.name);
        for (item, (kind, name)) in self.items.iter().zip(SLOTS) {
            let state = item.state(v);
            if state == State::Absent {
                continue;
            }
            if state == State::Cfg {
                s += "    #[cfg(unix)]\n";
            }
            let default = state == State::Default;
            let bound = if state == State::Sized {
                " where Self: Sized"
            } else {
                ""
            };
            s += &match kind {
                ItemKind::Fn if default => format!("    fn {name}(&self) -> u8 {{\n        1\n    }}\n"),
                ItemKind::Fn => format!("    /// Doc.\n    fn {name}(&self) -> u8{bound};\n"),
                ItemKind::Type if default => format!("    type {name} = u8;\n"),
                ItemKind::Type => format!("    type {name}{bound};\n"),
                ItemKind::Const if default => format!("    const {name}: u8 = 1;\n"),
                ItemKind::Const => format!("    const {name}: u8;\n"),
            };
        }
        if self.form == TraitForm::MacroBody {
            s += "    more_items!();\n";
        }
        s + "}\n"
    }
}

/// Where an impl is and how it names its trait.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Bare,
    InFn,
    SelfPath,
    /// `use super::*` in a test module.
    GlobMod,
    /// `use super::Shape` in a module.
    UseMod,
    AliasMod,
    SuperPath,
    // In the second file.
    Import,
    ImportInFn,
    CratePath,
    CrateAlias,
    // Another crate's trait of the same name.
    OtherUse,
    OtherPath,
    OtherPathFar,
}
const PLACES: [Place; 14] = [
    Place::Bare,
    Place::InFn,
    Place::SelfPath,
    Place::GlobMod,
    Place::UseMod,
    Place::AliasMod,
    Place::SuperPath,
    Place::Import,
    Place::ImportInFn,
    Place::CratePath,
    Place::CrateAlias,
    Place::OtherUse,
    Place::OtherPath,
    Place::OtherPathFar,
];

impl Place {
    fn file(self) -> usize {
        usize::from(matches!(
            self,
            Place::Import
                | Place::ImportInFn
                | Place::CratePath
                | Place::CrateAlias
                | Place::OtherPathFar
        ))
    }

    fn namesake(self) -> bool {
        matches!(
            self,
            Place::OtherUse | Place::OtherPath | Place::OtherPathFar
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ImplForm {
    Plain,
    Generic,
    /// Attributes that change no items.
    Allow,
    Async,
    // The check leaves these out.
    Cfg,
    Unknown,
    /// An unknown attribute on the module around it, if it has one.
    UnknownMod,
    MacroBody,
    /// Written by a `macro_rules!` macro.
    Generated,
    Derived,
}

impl ImplForm {
    fn judged(self) -> bool {
        matches!(
            self,
            ImplForm::Plain | ImplForm::Generic | ImplForm::Allow | ImplForm::Async
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stale {
    No,
    /// It lacks an item its own version of the trait requires.
    FromTheStart,
    /// The sides did not update it for the items they added.
    NotUpdated,
}

#[derive(Clone, Debug)]
struct Impl {
    of: usize,
    /// The version that adds it: `Base`, `A` or `B`.
    origin: Version,
    place: Place,
    form: ImplForm,
    /// Which items with a default it defines, by slot.
    overrides: u8,
    /// Which newly required items the merge resolution added, by slot.
    adapted: u8,
    stale: Stale,
    /// Its items have a `#[cfg]`.
    cfg_items: bool,
}

fn bit(mask: u8, slot: usize) -> bool {
    mask & (1 << slot) != 0
}

#[derive(Clone, Debug)]
struct Case {
    traits: Vec<Trait>,
    impls: Vec<Impl>,
    a_is_ours: bool,
    two_files: bool,
}

/// Each file's path and its base, ours, theirs and merged text.
type Texts = Vec<(&'static str, [String; 4])>;

impl Case {
    fn exists(&self, origin: Version, v: Version) -> bool {
        origin == Base || v == origin || v == Merged
    }

    /// The items impl `m` defines in version `v`.
    fn provided(&self, m: &Impl, v: Version) -> Vec<usize> {
        let t = &self.traits[m.of];
        // The version of the trait it is written for.
        let view = match m.origin {
            Base if m.stale == Stale::NotUpdated => Base,
            Base => v,
            side => side,
        };
        let must = |s| matches!(s, State::Required | State::Sized | State::Cfg);
        let mut out = t.slots(view, must);
        if m.stale == Stale::FromTheStart {
            let first = t.slots(m.origin, |s| s == State::Required).first().copied();
            out.retain(|i| Some(*i) != first);
        }
        let more = |i: &usize| {
            (bit(m.overrides, *i) && t.items[*i].state(view) == State::Default)
                || (v == Merged && bit(m.adapted, *i) && t.items[*i].state(v) == State::Required)
        };
        out.extend((0..SLOTS.len()).filter(more));
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The items impl `m` lacks in version `v`, of those its trait requires.
    fn missing(&self, m: &Impl, v: Version) -> Vec<usize> {
        let provided = self.provided(m, v);
        let mut out = self.traits[m.of].slots(v, |s| s == State::Required);
        out.retain(|i| !provided.contains(i));
        out
    }

    /// Whether the check may judge impl `m` at all.
    fn judged(&self, m: &Impl) -> bool {
        self.traits[m.of].judged() && m.form.judged() && !m.place.namesake()
    }

    /// Whether some impl of the trait was broken before the merge.
    fn broken_before(&self, of: usize) -> bool {
        [Base, A, B].into_iter().any(|v| {
            self.impls.iter().any(|m| {
                m.of == of
                    && self.exists(m.origin, v)
                    && self.judged(m)
                    && !self.missing(m, v).is_empty()
            })
        })
    }

    /// The impls the merge broke.
    fn broken(&self) -> Vec<usize> {
        let bad = |i: &usize| {
            let m = &self.impls[*i];
            self.judged(m) && !self.missing(m, Merged).is_empty() && !self.broken_before(m.of)
        };
        (0..self.impls.len()).filter(bad).collect()
    }

    fn side(&self, v: Version) -> MergeSide {
        if (v == A) == self.a_is_ours {
            MergeSide::Ours
        } else {
            MergeSide::Theirs
        }
    }

    fn expected(&self) -> Vec<Finding> {
        let word = |s| match s {
            MergeSide::Ours => "ours",
            MergeSide::Theirs => "theirs",
        };
        let finding = |i: usize| {
            let m = &self.impls[i];
            let missing = self.missing(m, Merged);
            let symbol = TRAITS[m.of];
            let (changer, _) = self.traits[m.of].items[missing[0]].change.unwrap();
            let side = self.side(changer);
            let names: Vec<String> = missing
                .iter()
                .map(|&s| format!("`{}`", SLOTS[s].1.trim_start_matches("r#")))
                .collect();
            Finding {
                path: Some(PATHS[m.place.file()].into()),
                kind: FindingKind::MissingField,
                symbol: symbol.into(),
                side: Some(side),
                message: format!(
                    "`{symbol}` requires {} since {}, but `impl {} for {}` from {} doesn't define {}",
                    names.join(", "),
                    word(side),
                    self.path(i).1,
                    self.implementor(i),
                    word(other(side)),
                    if names.len() == 1 { "it" } else { "them" },
                ),
            }
        };
        sorted(self.broken().into_iter().map(finding).collect())
    }

    // ------------------------------------------------------------ Text

    /// The impl whose module imports the trait's bare name in the first file.
    ///
    /// The check gives up on a name that two `use`s of a file bind, or one in
    /// another module than the impl (a miss). So only one impl does that, and
    /// the others then don't write the bare name.
    fn importer(&self, of: usize) -> Option<usize> {
        let imports = |m: &Impl| m.of == of && matches!(m.place, Place::UseMod | Place::OtherUse);
        self.impls.iter().position(imports)
    }

    /// The `use` impl `i` needs in its module, and its trait as written.
    fn path(&self, i: usize) -> (Option<String>, String) {
        let m = &self.impls[i];
        let t = &self.traits[m.of];
        let name = t.name;
        let full = if t.inner {
            format!("api::{name}")
        } else {
            name.into()
        };
        let importer = self.importer(m.of);
        let bare = !t.inner && importer.is_none();
        let alias = format!("{name}{i}");
        let import = |from: String| {
            if importer == Some(i) {
                (Some(from), name.to_string())
            } else {
                (Some(format!("{from} as {alias}")), alias.clone())
            }
        };
        let (import, path) = match m.place {
            Place::Bare | Place::InFn if bare => (None, name.into()),
            Place::Bare if t.inner => (None, full),
            Place::Bare | Place::InFn | Place::SelfPath => (None, format!("self::{full}")),
            Place::GlobMod if bare => (Some("super::*".into()), name.into()),
            Place::GlobMod | Place::SuperPath => (None, format!("super::{full}")),
            Place::UseMod => import(format!("super::{full}")),
            Place::AliasMod => (Some(format!("super::{full} as {alias}")), alias.clone()),
            Place::Import | Place::ImportInFn => (None, name.into()),
            Place::CratePath => (None, format!("crate::m::{full}")),
            Place::CrateAlias => (Some(format!("crate::m::{full} as {alias}")), alias.clone()),
            Place::OtherUse => import(format!("other::{name}")),
            Place::OtherPath | Place::OtherPathFar => (None, format!("other::{name}")),
        };
        let args = if t.form == TraitForm::Generic {
            "<u8>"
        } else {
            ""
        };
        (import, path + args)
    }

    fn implementor(&self, i: usize) -> String {
        let args = if self.impls[i].form == ImplForm::Generic {
            "<X>"
        } else {
            ""
        };
        format!("T{i}{args}")
    }

    fn render_impl(&self, i: usize, v: Version) -> String {
        let m = &self.impls[i];
        let (import, path) = self.path(i);
        let ty = self.implementor(i);
        let mut body = String::new();
        for (kind, name) in self.provided(m, v).into_iter().map(|s| SLOTS[s]) {
            if m.cfg_items {
                body += "    #[cfg(unix)]\n";
            }
            body += &match kind {
                ItemKind::Fn => format!("    fn {name}(&self) -> u8 {{\n        2\n    }}\n"),
                ItemKind::Type => format!("    type {name} = u16;\n"),
                ItemKind::Const => format!("    const {name}: u8 = 2;\n"),
            };
        }
        if m.form == ImplForm::MacroBody {
            body += "    rest!();\n";
        }
        let in_mod = matches!(
            m.place,
            Place::GlobMod
                | Place::UseMod
                | Place::AliasMod
                | Place::SuperPath
                | Place::CrateAlias
                | Place::OtherUse
        );
        let attr = match m.form {
            ImplForm::Allow => "#[allow(dead_code)]\n// Why.\n",
            ImplForm::Async => "#[async_trait::async_trait]\n",
            ImplForm::Cfg => "#[cfg(unix)]\n",
            ImplForm::Unknown => "#[fill]\n",
            ImplForm::UnknownMod if !in_mod => "#[fill]\n",
            _ => "",
        };
        let item = format!("{attr}impl {path} for {ty} {{\n{body}}}\n");
        let text = match m.form {
            ImplForm::Generic => format!(
                "struct {ty}(X);\n\n{}",
                item.replacen("impl ", "impl<X: Clone> ", 1)
            ),
            ImplForm::Derived => format!("#[derive({path})]\nstruct {ty};\n"),
            ImplForm::Generated => format!(
                "struct {ty};\n\nmacro_rules! make{i} {{\n($t:ty) => {{\n{}}};\n}}\nmake{i}!({ty});\n",
                item.replacen(&format!("for {ty}"), "for $t", 1)
            ),
            _ => format!("struct {ty};\n\n{item}"),
        };
        if in_mod {
            let attr = match m.form {
                ImplForm::UnknownMod => "#[fill]\n",
                _ if m.place == Place::GlobMod => "#[cfg(test)]\n",
                _ => "",
            };
            let import = import.map_or(String::new(), |u| format!("use {u};\n\n"));
            format!("{attr}mod k{i} {{\n{import}{text}}}\n")
        } else if matches!(m.place, Place::InFn | Place::ImportInFn) {
            format!("fn f{i}() {{\n{text}}}\n")
        } else {
            text
        }
    }

    fn render(&self, v: Version, file: usize) -> String {
        let mut s = String::new();
        for t in &self.traits {
            let home = if t.inner { "api::" } else { "" };
            let name = t.name;
            if file == 1 {
                s += &format!("use crate::m::{home}{name};\n");
            }
        }
        if file == 0 {
            for t in &self.traits {
                if t.twin.is_some_and(|origin| self.exists(origin, v)) {
                    let name = t.name;
                    s += &format!(
                        "mod twin_{} {{\npub trait {name} {{\n    fn own(&self);\n}}\n\nstruct Own;\n\n\
                         impl {name} for Own {{\n    fn own(&self) {{}}\n}}\n}}\n\n",
                        name.to_lowercase()
                    );
                }
            }
            for inner in [false, true] {
                let here: String = self
                    .traits
                    .iter()
                    .filter(|t| t.inner == inner)
                    .map(|t| t.declare(v) + "\n")
                    .collect();
                if inner && !here.is_empty() {
                    s += &format!("pub mod api {{\n{here}}}\n\n");
                } else {
                    s += &here;
                }
            }
        }
        for (i, m) in self.impls.iter().enumerate() {
            if m.place.file() == file && self.exists(m.origin, v) {
                s.push('\n');
                s += &self.render_impl(i, v);
            }
        }
        s
    }

    fn texts(&self, versions: [Version; 4]) -> Texts {
        (0..=usize::from(self.two_files))
            .map(|file| (PATHS[file], versions.map(|v| self.render(v, file))))
            .collect()
    }

    fn merge(&self) -> Texts {
        self.texts(if self.a_is_ours {
            [Base, A, B, Merged]
        } else {
            [Base, B, A, Merged]
        })
    }
}

fn show(files: &Texts) -> String {
    let mut s = String::new();
    for (path, versions) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            s += &format!("--- {path} {label}\n{text}");
        }
    }
    s
}

// ---------------------------------------------------------------- Generator

fn side() -> impl Strategy<Value = Version> {
    prop_oneof![Just(A), Just(B)]
}

fn items() -> impl Strategy<Value = Item> {
    use State::*;
    let states = prop_oneof![
        8 => Just((Absent, None)),
        8 => Just((Required, None)),
        4 => Just((Default, None)),
        4 => Just((Absent, Some(Required))),
        2 => Just((Default, Some(Required))),
        2 => Just((Absent, Some(Default))),
        1 => Just((Required, Some(Default))),
        1 => Just((Absent, Some(Sized))),
        1 => Just((Absent, Some(Cfg))),
    ];
    (states, side()).prop_map(|((base, new), side)| Item {
        base,
        change: new.map(|new| (side, new)),
    })
}

fn traits() -> impl Strategy<Value = Trait> {
    let form = prop_oneof![
        20 => Just(TraitForm::Plain),
        5 => Just(TraitForm::Generic),
        4 => Just(TraitForm::Async),
        1 => Just(TraitForm::Mock),
        1 => Just(TraitForm::Cfg),
        1 => Just(TraitForm::MacroBody),
    ];
    let twin = prop_oneof![
        20 => Just(None),
        1 => Just(Some(Base)),
        1 => side().prop_map(Some),
    ];
    (
        prop::collection::vec(items(), SLOTS.len()),
        form,
        prop::bool::weighted(0.25),
        twin,
    )
        .prop_map(|(mut items, form, inner, twin)| {
            for (item, (kind, _)) in items.iter_mut().zip(SLOTS) {
                // A constant has no `where` clause.
                if let (ItemKind::Const, Some((_, s @ State::Sized))) = (kind, &mut item.change) {
                    *s = State::Cfg;
                }
            }
            Trait {
                name: TRAITS[0],
                items,
                form,
                inner,
                twin,
            }
        })
}

fn impls() -> impl Strategy<Value = Impl> {
    let form = prop_oneof![
        12 => Just(ImplForm::Plain),
        3 => Just(ImplForm::Generic),
        2 => Just(ImplForm::Allow),
        2 => Just(ImplForm::Async),
        1 => Just(ImplForm::Cfg),
        1 => Just(ImplForm::Unknown),
        1 => Just(ImplForm::UnknownMod),
        1 => Just(ImplForm::MacroBody),
        1 => Just(ImplForm::Generated),
        1 => Just(ImplForm::Derived),
    ];
    let stale = prop_oneof![
        30 => Just(Stale::No),
        1 => Just(Stale::FromTheStart),
        1 => Just(Stale::NotUpdated),
    ];
    (
        0usize..TRAITS.len(),
        prop_oneof![1 => Just(Base), 3 => side()],
        prop::sample::select(PLACES.to_vec()),
        form,
        any::<u8>(),
        prop_oneof![6 => Just(0), 2 => any::<u8>(), 1 => Just(u8::MAX)],
        stale,
        prop::bool::weighted(0.15),
    )
        .prop_map(
            |(of, origin, place, form, overrides, adapted, stale, cfg_items)| Impl {
                of,
                origin,
                place,
                form,
                overrides,
                adapted,
                stale,
                cfg_items,
            },
        )
}

fn cases() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(traits(), 1..=TRAITS.len()),
        prop::collection::vec(impls(), 1..6),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(mut traits, mut impls, a_is_ours, two_files)| {
            for (t, name) in traits.iter_mut().zip(TRAITS) {
                t.name = name;
            }
            for m in &mut impls {
                m.of %= traits.len();
                if !two_files {
                    m.place = match m.place {
                        Place::OtherPathFar => Place::OtherPath,
                        // The same way to name it, in the first file.
                        Place::Import => Place::Bare,
                        Place::ImportInFn => Place::InFn,
                        Place::CratePath => Place::SelfPath,
                        Place::CrateAlias => Place::AliasMod,
                        place => place,
                    };
                }
            }
            Case {
                traits,
                impls,
                a_is_ours,
                two_files,
            }
        })
}

// ---------------------------------------------------------------- Check

fn sorted(mut found: Vec<Finding>) -> Vec<Finding> {
    found.sort_by(|a, b| (&a.path, &a.message).cmp(&(&b.path, &b.message)));
    found
}

/// The check's findings. Nothing else the generator writes can be a missing
/// field: it has no struct literal and no match.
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
    sorted(found)
}

fn rust() -> Language {
    Language::from_path(std::path::Path::new(PATHS[0])).unwrap()
}

/// [`findings`] of one file without a path, as the merge driver checks it.
fn findings_without_path([base, ours, theirs, merged]: &[String; 4]) -> Vec<Finding> {
    let mut found = check(rust(), base, ours, theirs, merged);
    found.retain(|f| f.kind == FindingKind::MissingField);
    sorted(found)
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
    fn an_impl_is_reported_exactly_when_the_merge_broke_it(c in cases()) {
        let files = c.merge();
        for (_, versions) in &files {
            for text in versions {
                // A text that doesn't parse would hide every finding.
                prop_assert!(parse_entities(rust(), text).is_ok(), "{}", text);
            }
        }
        let found = findings(&files);
        let expected = c.expected();
        prop_assert_eq!(&found, &expected, "\n{}", show(&files));
        if let [(_, versions)] = files.as_slice() {
            let mut alone = findings_without_path(versions);
            for f in &mut alone {
                prop_assert_eq!(&f.path, &None);
                f.path = Some(PATHS[0].into());
            }
            prop_assert_eq!(alone, expected, "without a path\n{}", show(&files));
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let files = c.merge();
        let back = Case { a_is_ours: !c.a_is_ours, ..c }.merge();
        let back = findings(&back).into_iter().map(swapped).collect();
        prop_assert_eq!(findings(&files), sorted(back), "\n{}", show(&files));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        // `Merged` as one side: it did both, and may be broken by itself.
        for v in [Base, A, B, Merged] {
            for versions in [[Base, v, Base, v], [Base, Base, v, v]] {
                let files = c.texts(versions);
                let found = findings(&files);
                prop_assert!(found.is_empty(), "{:?}: {:#?}\n{}", versions, found, show(&files));
            }
        }
    }
}

/// Why an impl that lacks an item the other side added is not reported.
const REASONS: [&str; 13] = [
    "item with a default",
    "item for sized types",
    "#[cfg] item",
    "generated by a macro",
    "derived",
    "macro call in the impl",
    "#[cfg] impl",
    "unknown attribute",
    "unknown attribute on the module",
    "another crate's trait",
    "two traits of that name",
    "unclear trait",
    "broken before",
];

fn reason(c: &Case, m: &Impl) -> Option<usize> {
    if m.origin == Base {
        return None;
    }
    let t = &c.traits[m.of];
    if c.missing(m, Merged).is_empty() {
        // It lacks nothing required: what else did the other side add?
        let provided = c.provided(m, Merged);
        let added = |state| {
            (0..SLOTS.len()).any(|i| {
                t.items[i].state(Merged) == state
                    && t.items[i].state(m.origin) == State::Absent
                    && !provided.contains(&i)
            })
        };
        return [State::Default, State::Sized, State::Cfg]
            .into_iter()
            .position(added);
    }
    Some(match m.form {
        ImplForm::Generated => 3,
        ImplForm::Derived => 4,
        ImplForm::MacroBody => 5,
        ImplForm::Cfg => 6,
        ImplForm::Unknown => 7,
        ImplForm::UnknownMod => 8,
        _ if m.place.namesake() => 9,
        _ if t.twin.is_some() => 10,
        _ if !t.judged() => 11,
        _ => 12,
    })
}

#[test]
fn generator_reaches_the_check() {
    const CASES: usize = 2048;
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let (mut broken, mut near) = (0, 0);
    // Several findings, in both files, for both traits, from both sides.
    let (mut several, mut two_files, mut two_traits, mut two_sides) = (0, 0, 0, 0);
    // Broken impls: with several missing items, partly adapted, that lost a
    // default, of a trait in `mod api`.
    let (mut several_items, mut half_adapted, mut lost_default, mut inner) = (0, 0, 0, 0);
    // Broken impls by the kind of a missing item, by `Place`, by `ImplForm`
    // and by `TraitForm`.
    let mut kinds = [0; 3];
    let mut places = [0; PLACES.len()];
    let mut forms = [0; 4];
    let mut trait_forms = [0; 3];
    // Fully adapted by the merge resolution.
    let mut adapted = 0;
    let mut reasons = [0; REASONS.len()];
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let bad = c.broken();
        let found = findings(&c.merge());
        assert_eq!(found.len(), bad.len());
        if bad.is_empty() {
            let seen: Vec<usize> = c.impls.iter().filter_map(|m| reason(&c, m)).collect();
            near += usize::from(!seen.is_empty());
            for (i, n) in reasons.iter_mut().enumerate() {
                *n += usize::from(seen.contains(&i));
            }
            let fixed = |m: &Impl| {
                let before = Impl {
                    adapted: 0,
                    ..m.clone()
                };
                c.judged(m)
                    && c.missing(m, Merged).is_empty()
                    && !c.missing(&before, Merged).is_empty()
            };
            adapted += usize::from(c.impls.iter().any(fixed));
            continue;
        }
        broken += 1;
        let differ = |f: &dyn Fn(&Finding, &Finding) -> bool| {
            usize::from(found.iter().any(|x| f(x, &found[0])))
        };
        several += usize::from(bad.len() > 1);
        two_files += differ(&|a, b| a.path != b.path);
        two_traits += differ(&|a, b| a.symbol != b.symbol);
        two_sides += differ(&|a, b| a.side != b.side);
        for m in bad.iter().map(|&i| &c.impls[i]) {
            let t = &c.traits[m.of];
            let missing = c.missing(m, Merged);
            let before = Impl {
                adapted: 0,
                ..m.clone()
            };
            several_items += usize::from(missing.len() > 1);
            half_adapted += usize::from(c.missing(&before, Merged).len() > missing.len());
            lost_default += usize::from(missing.iter().any(|&i| t.items[i].base == State::Default));
            inner += usize::from(t.inner);
            for (i, n) in kinds.iter_mut().enumerate() {
                *n += usize::from(missing.iter().any(|&s| SLOTS[s].0 as usize == i));
            }
            places[m.place as usize] += 1;
            forms[m.form as usize] += 1;
            trait_forms[t.form as usize] += 1;
        }
    }
    eprintln!(
        "{CASES} cases: broken {broken}, several {several}, in two files {two_files}, \
         two traits {two_traits}, two sides {two_sides}; several items {several_items}, \
         half adapted {half_adapted}, lost default {lost_default}, inner {inner}, \
         kinds {kinds:?}, places {places:?}, forms {forms:?}, trait forms {trait_forms:?}; \
         near misses {near}, adapted {adapted}: {:?}",
        REASONS.iter().zip(reasons).collect::<Vec<_>>()
    );
    assert!(broken >= CASES / 10 && near >= CASES / 10);
    let all = [several, two_files, two_traits, two_sides];
    assert!(all.iter().all(|n| *n >= 5));
    let all = [several_items, half_adapted, lost_default, inner, adapted];
    assert!(all.iter().all(|n| *n >= 10));
    // A namesake's impl is never broken.
    let reported = PLACES.iter().zip(places).filter(|(p, _)| !p.namesake());
    assert!(reported.into_iter().all(|(_, n)| n >= 10));
    assert!(kinds.iter().chain(&forms).all(|n| *n >= 10));
    assert!(trait_forms.iter().all(|n| *n >= 10));
    assert!(reasons.iter().all(|n| *n >= 10));
}
