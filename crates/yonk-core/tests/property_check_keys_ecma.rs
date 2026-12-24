//! Check removed object keys (`checks/keys_ecma.rs`) against a model of a
//! constant object `K`: each side removes, renames, adds or rewrites keys and
//! adds uses, in the file that declares `K` or in one that imports it. A new
//! `K.b` breaks if base and its own side had `b` and the merge does not.
//!
//! The model keeps the check's documented caution: a write, a shadow or an
//! alias of `K` anywhere silences every key of it.
use std::collections::BTreeMap;

use proptest::{
    prelude::*,
    sample::Index,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, identifier_offsets, FileVersions, Finding, FindingKind, MergeSide};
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

/// Key names. Some contain another, and every object has a `toString`.
const NAMES: [&str; 8] = [
    "limit", "limits", "size", "path", "owner", "$tag", "retry", INHERITED,
];
const INHERITED: &str = "toString";
const OBJECTS: [&str; 3] = ["K", "Colors", "$SIZES"];
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The declaring file, the importing one and how that names the first.
const LAYOUTS: [[&str; 3]; 6] = [
    ["src/k.ts", "src/u.ts", "./k"],
    ["src/k.ts", "src/u.ts", "./k.js"],
    ["src/k/index.ts", "src/u.tsx", "./k"],
    ["k.ts", "a/b/u.ts", "../../k"],
    ["k.tsx", "u.tsx", "./k"],
    ["k.js", "u.js", "./k.js"],
];

/// The text around the object literal, and the first `CLOSED` make its keys
/// certain. The first `PLAIN` are also JavaScript.
const WRAPPERS: [[&str; 3]; 10] = [
    ["const", " = ", ""],
    ["const", " = Object.freeze(", ")"],
    ["const", " = ", " as const"],
    ["const", " = ", " satisfies Shape"],
    ["const", " = ", " as const satisfies Shape"],
    ["const", " = Object.freeze(", " as const)"],
    ["const", ": Record<string, any> = ", ""],
    ["const", ": Shape = Object.freeze(", ")"],
    ["const", " = ", " as Record<string, any>"],
    ["let", " = ", ""],
];
const PLAIN: usize = 2;
const CLOSED: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// Needs the key.
    Read,
    /// Copes with a missing key.
    Tolerant,
    /// Not of the key, though it may look like it.
    Unrelated,
    Shadow,
    Write,
    Alias,
}
use Kind::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Syntax {
    Js,
    Ts,
    Tsx,
}
use Syntax::*;

fn syntax(path: &str) -> Syntax {
    match path.rsplit('.').next() {
        Some("js") => Js,
        Some("tsx") => Tsx,
        _ => Ts,
    }
}

fn language(path: &str) -> Language {
    match syntax(path) {
        Js => Language::JavaScript,
        Ts => Language::TypeScript,
        Tsx => Language::Tsx,
    }
}

/// A statement with `@O` for the object, `@K` for the key and `@N` for a
/// unique name; the number is how often it needs the key.
type Form = (Kind, Syntax, usize, &'static str);
const FORMS: [Form; 56] = [
    (Read, Js, 1, "export function @N() {\n  return @O.@K;\n}"),
    (Read, Js, 1, "use(@O['@K']);"),
    (Read, Js, 1, "use(@O[\"@K\"]);"),
    (Read, Js, 1, "use((@O).@K);"),
    (Read, Js, 1, "export const @N = () => @O.@K + 1;"),
    (Read, Js, 2, "use(@O.@K, @O['@K']);"),
    (Read, Js, 1, "use(`at ${@O.@K}`);"),
    (Read, Js, 1, "use(@O.@K.length ?? 0);"),
    (Read, Js, 1, "use(other() ?? @O.@K);"),
    (Read, Js, 1, "use(Object.keys(@O), @O.@K);"),
    (Read, Js, 1, "class @N {\n  value = @O.@K;\n}"),
    (Read, Js, 1, "const { x = @O.@K } = other();"),
    (Read, Js, 1, "box[@O.@K] = 1;"),
    (Read, Js, 1, "use({ @K: @O.@K });"),
    (Read, Js, 2, "use(@O.@K ?? 0, @O.@K, @O\n  .@K);"),
    (Read, Ts, 1, "use((@O)!.@K);"),
    (Read, Ts, 1, "use(@O.@K! as number);"),
    (Read, Ts, 1, "export type @N = typeof @O.@K;"),
    (Read, Tsx, 1, "const @N = <p title=\"x\">{@O.@K}</p>;"),
    (Tolerant, Js, 0, "use(@O?.@K);"),
    (Tolerant, Js, 0, "use(@O?.['@K']);"),
    (Tolerant, Js, 0, "use(@O.@K ?? 0);"),
    (Tolerant, Js, 0, "use((@O['@K']) || 0);"),
    (Tolerant, Js, 0, "use(@O.@K?.length);"),
    (Tolerant, Js, 0, "@O.@K?.();"),
    (Tolerant, Js, 0, "use(typeof @O.@K === 'undefined');"),
    (Tolerant, Ts, 0, "use((@O.@K as number) ?? 0);"),
    (Unrelated, Js, 0, "use(box.@K);"),
    (Unrelated, Js, 0, "use(box.@O.@K);"),
    (Unrelated, Js, 0, "use('@O.@K'); // @O.@K"),
    (Unrelated, Js, 0, "use(Object.values(@O));"),
    (Unrelated, Js, 0, "use({ @K: 1 });"),
    (Shadow, Js, 0, "function @N(@O) {\n  return @O.@K;\n}"),
    (Shadow, Js, 0, "const @N = @O => @O.@K;"),
    (Shadow, Js, 0, "function @N() {\n  const @O = other();\n  return @O.@K;\n}"),
    (Shadow, Js, 0, "function @N() {\n  const { @O } = other();\n  return @O.@K;\n}"),
    (Shadow, Js, 0, "function @N({ x: @O }) {\n  return @O.@K;\n}"),
    (Shadow, Js, 0, "function @N() {\n  function @O() {}\n  return @O.@K;\n}"),
    (Shadow, Js, 0, "function @N() {\n  class @O {}\n  return @O.@K;\n}"),
    (Shadow, Js, 0, "for (const @O of other()) use(@O.@K);"),
    (Shadow, Js, 0, "try {\n  other();\n} catch (@O) {\n  use(@O.@K);\n}"),
    (Write, Js, 0, "@O.@K = 1;\nuse(@O.@K);"),
    (Write, Js, 0, "@O['@K'] = 1;\nuse(@O.@K);"),
    (Write, Js, 0, "@O.@K ??= 1;\nuse(@O.@K);"),
    (Write, Js, 0, "@O.@K++;"),
    (Write, Js, 0, "delete @O.@K;"),
    (Write, Js, 0, "[@O.@K] = other();\nuse(@O.@K);"),
    (Write, Js, 0, "({ x: @O.@K } = other());\nuse(@O.@K);"),
    (Write, Js, 0, "for (@O.@K of other()) use(@O.@K);"),
    (Write, Js, 0, "Object.assign(@O, other());\nuse(@O.@K);"),
    (Write, Ts, 0, "(@O.@K as any) = 1;\nuse(@O.@K);"),
    (Alias, Js, 0, "const @N = @O;\nuse(@O.@K);"),
    (Alias, Js, 0, "use(@O, @O.@K);"),
    (Alias, Js, 0, "use({ @O }, @O.@K);"),
    (Alias, Js, 0, "if ('@K' in @O) use(@O.@K);"),
    (Alias, Js, 0, "const { @K: @N } = @O;"),
];

/// Statements of its own that every file has.
const PAD: &str = "\nfunction pad() {\n  other();\n}\n\n";

/// How the value of a key is written, `@K` with the key's name in quotes or
/// not. The last uses `this`, which may set any key.
const VALUES: [&str; 8] = [
    "@K: 1",
    "@K: 'limit'",
    "@K: { size: 2 }",
    "@K: [1, 2]",
    "@K: 3 as number",
    "@K: () => 1",
    "@K() {\n    return 1;\n  }",
    "@K() {\n    return this;\n  }",
];
const CASTS: usize = 4;
/// From here on, the parser makes the key an entity of its own.
const FUNCTIONS: usize = 5;
const USES_THIS: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
    name: &'static str,
    value: usize,
    /// None, single or double.
    quotes: usize,
}

/// What a side does with a key of base.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Remove,
    Rename(&'static str),
    Requote(usize),
    SetValue(usize),
}
use Action::*;

#[derive(Clone, Debug)]
struct Use {
    form: Form,
    key: &'static str,
    /// In the importing file.
    imported: bool,
    name: String,
    /// The side that adds it; `None` for one base has.
    added: Option<usize>,
    /// The side that deletes it, if base has it.
    deleted: Option<usize>,
}

#[derive(Clone, Debug, Default)]
struct Edit {
    /// By key of base.
    actions: Vec<Option<Action>>,
    added: Vec<Key>,
    spread: bool,
    reversed: bool,
    wrapper: Option<usize>,
}

/// What the importing file's `K` is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Module {
    Home,
    Another(&'static str),
    /// The declaring file does not export it.
    Private,
}

/// Which versions have the import.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Import {
    Always,
    AddedBy(usize),
    /// With the whole file.
    NewFile(usize),
}

#[derive(Clone, Debug)]
struct Case {
    object: &'static str,
    layout: [&'static str; 3],
    two_files: bool,
    module: Module,
    import: Import,
    aliased: bool,
    export_clause: bool,
    one_line: bool,
    wrapper: usize,
    spread: bool,
    keys: Vec<Key>,
    edits: [Edit; 2],
    /// The side whose action the merge takes where both change a key.
    winner: usize,
    uses: Vec<Use>,
}

/// The object and its uses in one version.
struct Version<'a> {
    keys: Vec<Key>,
    spread: bool,
    wrapper: usize,
    uses: Vec<&'a Use>,
}

impl Version<'_> {
    fn has(&self, name: &str) -> bool {
        self.keys.iter().any(|k| k.name == name)
    }
}

/// Why a new use of a key that the other side changed is no finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Why {
    StillSet,
    UserLacksIt,
    Typed,
    Spread,
    Inherited,
    UsesThis,
    Shadowed,
    Written,
    Aliased,
    RemoverUsesIt,
    Tolerated,
    OtherModule,
}
const WHYS: [Why; 12] = [
    Why::StillSet,
    Why::UserLacksIt,
    Why::Typed,
    Why::Spread,
    Why::Inherited,
    Why::UsesThis,
    Why::Shadowed,
    Why::Written,
    Why::Aliased,
    Why::RemoverUsesIt,
    Why::Tolerated,
    Why::OtherModule,
];

/// Uses of a lost key in one file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Broken {
    path: &'static str,
    key: &'static str,
    /// The removing side, as an index into `SIDES`.
    side: usize,
    uses: usize,
}

const VERSIONS: [[bool; 2]; 4] = [[false, false], [true, false], [false, true], [true, true]];

impl Case {
    /// Base with the edits of the given sides.
    fn version(&self, sides: [bool; 2]) -> Version<'_> {
        let edits = || (0..2).filter(|s| sides[*s]).map(|s| &self.edits[s]);
        let mut keys = Vec::new();
        for (i, key) in self.keys.iter().enumerate() {
            let mut key = *key;
            let action = |s: usize| self.edits[s].actions[i].filter(|_| sides[s]);
            match action(self.winner).or(action(1 - self.winner)) {
                Some(Remove) => continue,
                Some(Rename(name)) => key.name = name,
                Some(Requote(quotes)) => key.quotes = quotes,
                Some(SetValue(value)) => key.value = value,
                None => {}
            }
            keys.push(key);
        }
        keys.extend(edits().flat_map(|e| &e.added));
        if edits().any(|e| e.reversed) {
            keys.reverse();
        }
        Version {
            keys,
            spread: self.spread || edits().any(|e| e.spread),
            wrapper: edits().find_map(|e| e.wrapper).unwrap_or(self.wrapper),
            uses: self
                .uses
                .iter()
                .filter(|u| u.added.map_or(true, |s| sides[s]))
                .filter(|u| !u.deleted.is_some_and(|s| sides[s]))
                .collect(),
        }
    }

    fn render_uses(&self, v: &Version, imported: bool) -> String {
        let local = if imported && self.aliased {
            "Local"
        } else {
            self.object
        };
        v.uses
            .iter()
            .filter(|u| u.imported == imported)
            .map(|u| {
                let text = u.form.3.replace("@O", local).replace("@K", u.key);
                text.replace("@N", &u.name) + "\n"
            })
            .collect()
    }

    fn render_home(&self, v: &Version) -> String {
        let mut entries: Vec<String> = v
            .keys
            .iter()
            .map(|k| {
                let quote = ["", "'", "\""][k.quotes];
                VALUES[k.value].replace("@K", &format!("{quote}{}{quote}", k.name))
            })
            .collect();
        if v.spread {
            entries.insert(0, "...rest".into());
        }
        let body = if entries.is_empty() {
            "{}".into()
        } else if self.one_line {
            format!("{{ {} }}", entries.join(", "))
        } else {
            format!("{{\n  // limit: 1\n  {},\n}}", entries.join(",\n  "))
        };
        let [keyword, open, close] = WRAPPERS[v.wrapper];
        let name = self.object;
        let public = !self.two_files || self.module != Module::Private;
        let (export, clause) = match (public, self.export_clause) {
            (false, _) => ("", String::new()),
            (true, false) => ("export ", String::new()),
            (true, true) => ("", format!("export {{ {name} }};\n")),
        };
        format!(
            "{clause}{export}{keyword} {name}{open}{body}{close};\n{PAD}{}",
            self.render_uses(v, false)
        )
    }

    fn render_importer(&self, v: &Version, sides: [bool; 2]) -> String {
        let has_import = match self.import {
            Import::NewFile(s) if !sides[s] => return String::new(),
            Import::AddedBy(s) => sides[s],
            _ => true,
        };
        let from = match self.module {
            Module::Another(from) => from,
            _ => self.layout[2],
        };
        let name = self.object;
        let import = match (has_import, self.aliased) {
            (false, _) => String::new(),
            (true, false) => format!("import {{ {name} }} from '{from}';\n"),
            (true, true) => format!("import {{ {name} as Local }} from '{from}';\n"),
        };
        format!("{import}{PAD}{}", self.render_uses(v, true))
    }

    /// base, ours, theirs and merged of each file.
    fn files(&self) -> Vec<(&'static str, [String; 4])> {
        let home = VERSIONS.map(|sides| self.render_home(&self.version(sides)));
        let mut files = vec![(self.layout[0], home)];
        if self.two_files {
            let text = VERSIONS.map(|sides| self.render_importer(&self.version(sides), sides));
            files.push((self.layout[1], text));
        }
        files
    }

    /// How often `v` needs `key` of the object, in the declaring file and in
    /// the importing one.
    fn reads(&self, v: &Version, key: &str) -> [usize; 2] {
        [false, true].map(|imported| {
            if imported && self.module != Module::Home {
                return 0;
            }
            let of_key = |u: &&&Use| u.imported == imported && u.key == key;
            v.uses.iter().filter(of_key).map(|u| u.form.2).sum()
        })
    }

    /// What the check must say about each key one side changed and the other
    /// added a use of.
    fn verdicts(&self) -> (Vec<Broken>, Vec<Why>) {
        let versions = VERSIONS.map(|sides| self.version(sides));
        let [base, .., merged] = &versions;
        let (mut broken, mut silent) = (Vec::new(), Vec::new());
        for side in 0..2 {
            let (removing, using) = (&versions[1 + side], &versions[2 - side]);
            for (i, &Key { name: key, .. }) in self.keys.iter().enumerate() {
                let new = self
                    .uses
                    .iter()
                    .any(|u| u.added == Some(1 - side) && u.key == key && u.form.0 != Unrelated);
                if !new || self.edits[side].actions[i].is_none() {
                    continue;
                }
                if removing.has(key) || merged.has(key) {
                    silent.push(Why::StillSet);
                    continue;
                }
                match self.excuse([base, removing, using, merged], key) {
                    Some(why) => silent.push(why),
                    None => {
                        for (uses, path) in self.reads(merged, key).into_iter().zip(self.layout) {
                            if uses > 0 {
                                broken.push(Broken {
                                    path,
                                    key,
                                    side,
                                    uses,
                                });
                            }
                        }
                    }
                }
            }
        }
        broken.sort();
        (broken, silent)
    }

    /// Why the loss of `key` breaks nothing that the check may report.
    fn excuse(&self, versions: [&Version; 4], key: &str) -> Option<Why> {
        let [_, removing, using, merged] = versions;
        // What can hide a write counts in the versions the uses are read in.
        let read_in = [removing, merged];
        let does = |kind: Kind| {
            let mut uses = read_in.iter().flat_map(|v| &v.uses);
            uses.any(|u| u.form.0 == kind)
        };
        let this = |v: &&Version| v.keys.iter().any(|k| k.value == USES_THIS);
        let none = |v: &Version| self.reads(v, key) == [0, 0];
        let reasons = [
            (Why::UserLacksIt, !using.has(key)),
            (Why::Typed, versions.iter().any(|v| v.wrapper >= CLOSED)),
            (Why::Spread, versions.iter().any(|v| v.spread)),
            (Why::Inherited, key == INHERITED),
            (Why::UsesThis, read_in.iter().any(this)),
            (Why::Shadowed, does(Shadow)),
            (Why::Written, does(Write)),
            (Why::Aliased, does(Alias)),
            (Why::RemoverUsesIt, !none(removing)),
        ];
        let found = reasons.into_iter().find(|(_, holds)| *holds);
        let nothing_read = || {
            let elsewhere = |u: &&Use| u.imported && u.key == key && u.form.0 == Read;
            none(merged).then(|| match merged.uses.iter().any(elsewhere) {
                true => Why::OtherModule,
                false => Why::Tolerated,
            })
        };
        found.map(|(why, _)| why).or_else(nothing_read)
    }

    /// Whether some version gives `key` a function, which other checks also
    /// see as a definition of its own.
    fn is_function(&self, key: &str) -> bool {
        VERSIONS.iter().any(|sides| {
            let v = self.version(*sides);
            v.keys.iter().any(|k| k.name == key && k.value >= FUNCTIONS)
        })
    }

    /// The check's findings on the merge, sorted.
    ///
    /// `broken_references` reports a lost function key by its bare name, and
    /// this check then leaves that file to it. Such a finding counts where a
    /// key must be reported; elsewhere it is not this check's.
    fn findings(&self, files: &[(&'static str, [String; 4])], expected: &[Broken]) -> Vec<Finding> {
        let mut found = if let [(path, [base, ours, theirs, merged])] = files {
            let lang = language(path);
            let mut found = check(lang, base, ours, theirs, merged);
            for f in &mut found {
                assert_eq!(f.path, None);
                f.path = Some(path.to_string());
            }
            found
        } else {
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
            check_merge(&versions)
        };
        found.retain(|f| {
            let same = |b: &Broken| {
                f.path.as_deref() == Some(b.path)
                    && f.symbol == b.key
                    && f.side == Some(SIDES[b.side])
            };
            f.kind == FindingKind::BrokenReference
                && NAMES.contains(&f.symbol.as_str())
                && (self.is_own(f) || !self.is_function(&f.symbol) || expected.iter().any(same))
        });
        found.sort();
        found
    }

    fn is_own(&self, f: &Finding) -> bool {
        f.message
            .starts_with(&format!("`{}.{}` ", self.object, f.symbol))
    }
}

/// An unresolved use: its kind, form, key (and whether to take one the other
/// side drops), file, and what may happen to it if base has it.
type Draft = (Kind, Index, Index, bool, bool, Option<usize>, bool);

fn draft() -> impl Strategy<Value = Draft> {
    (
        prop_oneof![
            28 => Just(Read),
            6 => Just(Tolerant),
            3 => Just(Unrelated),
            1 => Just(Shadow),
            1 => Just(Write),
            1 => Just(Alias),
        ],
        any::<Index>(),
        any::<Index>(),
        prop::bool::weighted(0.75),
        any::<bool>(),
        prop::option::weighted(0.2, 0usize..2),
        prop::bool::weighted(0.15),
    )
}

fn value() -> impl Strategy<Value = usize> {
    prop_oneof![40 => 0..USES_THIS, 1 => Just(USES_THIS)]
}

/// Before its names are chosen: actions by key, added keys, a spread, the
/// order and a new wrapper.
type DraftEdit = (
    Vec<(Index, usize, Index, usize, usize)>,
    Vec<(Index, usize, usize)>,
    bool,
    bool,
    Option<usize>,
);

fn draft_edit() -> impl Strategy<Value = DraftEdit> {
    let kind = prop_oneof![4 => Just(0usize), 3 => Just(1), 1 => Just(2), 1 => Just(3)];
    (
        prop::collection::vec(
            (any::<Index>(), kind, any::<Index>(), 0usize..3, value()),
            0..3,
        ),
        prop::collection::vec((any::<Index>(), value(), 0usize..3), 0..2),
        prop::bool::weighted(0.03),
        prop::bool::weighted(0.1),
        prop::option::weighted(0.05, 0..WRAPPERS.len()),
    )
}

/// Finish an edit: new names are ones the side's object does not have.
fn edit(keys: &[Key], (actions, added, spread, reversed, wrapper): DraftEdit) -> Edit {
    let mut names: Vec<&str> = keys.iter().map(|k| k.name).collect();
    let free = |names: &[&str], pick: &Index| {
        let free: Vec<_> = NAMES.into_iter().filter(|n| !names.contains(n)).collect();
        *pick.get(&free)
    };
    let mut out = vec![None; keys.len()];
    for (at, kind, name, quotes, value) in actions {
        let at = at.index(keys.len());
        let key = keys[at];
        if out[at].is_some() {
            continue;
        }
        out[at] = Some(match kind {
            0 | 1 => {
                names.retain(|n| *n != key.name);
                if kind == 0 {
                    Remove
                } else {
                    let mut taken = names.clone();
                    taken.push(key.name);
                    let name = free(&taken, &name);
                    names.push(name);
                    Rename(name)
                }
            }
            2 => Requote((key.quotes + 1 + quotes % 2) % 3),
            _ => SetValue(value),
        });
    }
    let added = added
        .into_iter()
        .map(|(name, value, quotes)| Key {
            name: free(&names, &name),
            value,
            quotes,
        })
        .collect();
    Edit {
        actions: out,
        added,
        spread,
        reversed,
        wrapper,
    }
}

fn cases() -> impl Strategy<Value = Case> {
    let names = Just(NAMES.to_vec()).prop_shuffle();
    let module = prop_oneof![
        8 => Just(Module::Home),
        1 => prop::sample::select(vec!["./other", "k", "../../../../k"]).prop_map(Module::Another),
        1 => Just(Module::Private),
    ];
    let import = prop_oneof![
        3 => Just(Import::Always),
        1 => (0usize..2).prop_map(Import::AddedBy),
        1 => (0usize..2).prop_map(Import::NewFile),
    ];
    (
        (
            prop::sample::select(OBJECTS.to_vec()),
            prop::sample::select(LAYOUTS.to_vec()),
            any::<bool>(),
            module,
            import,
            prop::bool::weighted(0.3),
        ),
        (
            prop::bool::weighted(0.3),
            prop::bool::weighted(0.3),
            prop_oneof![8 => 0..CLOSED, 1 => CLOSED..WRAPPERS.len()],
            prop::bool::weighted(0.05),
            0usize..2,
        ),
        (
            names,
            prop::collection::vec((value(), 0usize..3), 1..5),
            [draft_edit(), draft_edit()],
        ),
        prop::collection::vec(draft(), 0..3),
        [
            prop::collection::vec(draft(), 0..4),
            prop::collection::vec(draft(), 0..4),
        ],
    )
        .prop_map(
            |(
                (object, layout, two_files, module, import, aliased),
                (export_clause, one_line, wrapper, spread, winner),
                (names, keys, edits),
                old,
                new,
            )| {
                let keys = names.into_iter().zip(keys);
                let keys: Vec<Key> = keys
                    .map(|(name, (value, quotes))| Key {
                        name,
                        value,
                        quotes,
                    })
                    .collect();
                let edits = edits.map(|e| edit(&keys, e));
                let mut case = Case {
                    object,
                    layout,
                    two_files,
                    module,
                    import,
                    aliased,
                    export_clause,
                    one_line,
                    wrapper,
                    spread,
                    keys,
                    edits,
                    winner,
                    uses: Vec::new(),
                };
                case.only_valid_syntax();
                case.add_uses(None, old);
                for (side, drafts) in new.into_iter().enumerate() {
                    case.add_uses(Some(side), drafts);
                }
                case
            },
        )
}

impl Case {
    /// JavaScript has no annotations or casts.
    fn only_valid_syntax(&mut self) {
        if syntax(self.layout[0]) != Js {
            return;
        }
        let wrappers = self.edits.iter_mut().filter_map(|e| e.wrapper.as_mut());
        for w in wrappers.chain([&mut self.wrapper]) {
            *w %= PLAIN;
        }
        let actions = self.edits.iter_mut().flat_map(|e| {
            let set = e.actions.iter_mut().filter_map(|a| match a {
                Some(SetValue(value)) => Some(value),
                _ => None,
            });
            set.chain(e.added.iter_mut().map(|k| &mut k.value))
        });
        for v in actions.chain(self.keys.iter_mut().map(|k| &mut k.value)) {
            if *v == CASTS {
                *v = 0;
            }
        }
    }

    fn add_uses(&mut self, added: Option<usize>, drafts: Vec<Draft>) {
        let sides = [added == Some(0), added == Some(1)];
        let own: Vec<_> = self.version(sides).keys.iter().map(|k| k.name).collect();
        // The keys of base that `side` no longer has.
        let dropped = |side: usize| -> Vec<&'static str> {
            let v = self.version([side == 0, side == 1]);
            let names = self.keys.iter().map(|k| k.name);
            names.filter(|n| !v.has(n)).collect()
        };
        let gone = [dropped(0), dropped(1)];
        let mut uses = Vec::new();
        for (i, (kind, form, key, lost, imported, deleted, forgotten)) in
            drafts.into_iter().enumerate()
        {
            let other = added.map_or(&[][..], |s| &gone[1 - s]);
            // Now and then a side uses a key it removed itself.
            let from: &[_] = match added {
                Some(s) if forgotten && !gone[s].is_empty() => &gone[s],
                _ if lost && !other.is_empty() => other,
                _ if own.is_empty() => continue,
                _ => &own,
            };
            let key = *key.get(from);
            // Only the side that adds an import can use it.
            let has_import = match self.import {
                Import::Always => true,
                Import::AddedBy(s) | Import::NewFile(s) => added == Some(s),
            };
            let imported = self.two_files && imported && has_import;
            let has = syntax(self.layout[usize::from(imported)]);
            let forms: Vec<Form> = FORMS
                .into_iter()
                .filter(|(k, needs, ..)| *k == kind && (*needs == Js || *needs == has || has == Tsx))
                .collect();
            // Who removes a key also removes its uses, unless it forgets one.
            let remover = (0..2).find(|s| gone[*s].contains(&key));
            let deleted = match added {
                Some(_) => None,
                None => remover.filter(|_| !forgotten).or(deleted),
            };
            uses.push(Use {
                form: *form.get(&forms),
                key,
                imported,
                name: format!("{}{i}", ["old", "mine", "yours"][added.map_or(0, |s| s + 1)]),
                added,
                deleted,
            });
        }
        self.uses.extend(uses);
    }
}

/// The finding with ours and theirs exchanged.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(|s| match s {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    });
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

fn show(files: &[(&'static str, [String; 4])]) -> String {
    let mut out = String::new();
    for (path, texts) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(texts) {
            out += &format!("--- {path} {label}\n{text}");
        }
    }
    out
}

/// The same files with other versions of base, ours, theirs and merged.
fn pick(files: &[(&'static str, [String; 4])], from: [usize; 4]) -> Vec<(&'static str, [String; 4])> {
    let texts = |t: &[String; 4]| from.map(|v| t[v].clone());
    files.iter().map(|(path, t)| (*path, texts(t))).collect()
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn lost_keys_are_reported_once_and_valid_uses_never(c in cases()) {
        let files = c.files();
        let (expected, silent) = c.verdicts();
        let found = c.findings(&files, &expected);
        let mut seen: Vec<_> = found
            .iter()
            .map(|f| (f.path.as_deref().unwrap(), f.symbol.as_str(), f.side))
            .collect();
        seen.sort();
        let wanted: Vec<_> = expected
            .iter()
            .map(|b| (b.path, b.key, Some(SIDES[b.side])))
            .collect();
        prop_assert_eq!(
            seen, wanted, "silent {:?}\n{:#?}\n{}", silent, found, show(&files)
        );
        for b in &expected {
            let same = |f: &&Finding| {
                f.path.as_deref() == Some(b.path)
                    && f.symbol == b.key
                    && f.side == Some(SIDES[b.side])
            };
            let f = found.iter().find(same).unwrap();
            let count = format!("added {} use", b.uses);
            prop_assert!(
                c.is_function(b.key) || (c.is_own(f) && f.message.contains(&count)),
                "expected {:?}\n{:#?}\n{}", b, f, show(&files)
            );
        }
    }

    /// A text with a syntax error would be silent for the wrong reason.
    #[test]
    fn every_generated_text_parses(c in cases()) {
        for (path, texts) in c.files() {
            for text in texts {
                let parsed = identifier_offsets(language(path), &text, c.object);
                prop_assert!(parsed.is_some(), "{}\n{}", path, text);
            }
        }
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        let files = c.files();
        for from in [[0, 1, 0, 1], [0, 0, 1, 1], [0, 2, 0, 2], [0, 0, 2, 2]] {
            let found = c.findings(&pick(&files, from), &[]);
            prop_assert_eq!(found, [], "{:?}\n{}", from, show(&files));
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let files = c.files();
        let (expected, _) = c.verdicts();
        let mirrored: Vec<_> = expected
            .iter()
            .map(|b| Broken { side: 1 - b.side, ..b.clone() })
            .collect();
        let found = c.findings(&files, &expected);
        let mut back: Vec<_> = c
            .findings(&pick(&files, [0, 2, 1, 3]), &mirrored)
            .into_iter()
            .map(swapped)
            .collect();
        back.sort();
        prop_assert_eq!(found, back, "{}", show(&files));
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
    const CASES: usize = 2048;
    // Cases with a finding, and ones without where one is close.
    let (mut broken, mut near) = (0, 0);
    let mut sides = [0; 2];
    let mut wrappers = [0; CLOSED];
    // One file, the declaring one of two, the importing one.
    let mut places = [0; 3];
    let mut syntaxes = [0; 3];
    let (mut renamed, mut aliased, mut functions, mut new_import) = (0, 0, 0, 0);
    let (mut several, mut both_ways) = (0, 0);
    let mut forms: BTreeMap<&str, usize> = BTreeMap::new();
    let mut why: BTreeMap<Why, usize> = BTreeMap::new();
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let (reports, silent) = c.verdicts();
        broken += usize::from(!reports.is_empty());
        near += usize::from(reports.is_empty() && !silent.is_empty());
        several += usize::from(reports.len() > 1);
        both_ways += usize::from((0..2).all(|s| reports.iter().any(|b| b.side == s)));
        for w in silent {
            *why.entry(w).or_default() += 1;
        }
        for b in &reports {
            let imported = b.path == c.layout[1];
            sides[b.side] += 1;
            wrappers[c.version([true, true]).wrapper] += 1;
            places[usize::from(c.two_files) + usize::from(imported)] += 1;
            syntaxes[syntax(b.path) as usize] += 1;
            let at = c.keys.iter().position(|k| k.name == b.key).unwrap();
            let action = c.edits[b.side].actions[at];
            renamed += usize::from(matches!(action, Some(Rename(_))));
            aliased += usize::from(imported && c.aliased);
            new_import += usize::from(imported && c.import != Import::Always);
            functions += usize::from(c.is_function(b.key));
            for u in &c.uses {
                if u.form.0 == Read && u.key == b.key && u.imported == imported {
                    *forms.entry(u.form.3).or_default() += 1;
                }
            }
        }
    }
    eprintln!(
        "of {CASES}: broken {broken}, near misses {near}; sides {sides:?}, wrappers {wrappers:?}, \
         places {places:?}, syntaxes {syntaxes:?}, renamed {renamed}, aliased {aliased}, \
         new import {new_import}, functions {functions}, several {several}, \
         both ways {both_ways}, silent {why:?}, forms {forms:?}"
    );
    assert!(broken * 10 >= CASES && near * 10 >= CASES);
    let counts = sides.iter().chain(&wrappers).chain(&places).chain(&syntaxes);
    assert!(counts.into_iter().all(|n| *n >= 10));
    assert!([renamed, aliased, new_import, functions, several].iter().all(|n| *n >= 10));
    assert!(both_ways >= 5);
    for w in WHYS {
        assert!(why.get(&w).is_some_and(|n| *n >= 5), "{w:?}: {why:?}");
    }
    for (kind, .., text) in FORMS {
        assert!(kind != Read || forms.contains_key(text), "{text}");
    }
}
