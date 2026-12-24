//! Check uses of a Java name whose import the other side removed
//! (`checks/imports.rs`) against a model of Java's scopes: one side removes
//! single or static imports, the other side adds uses of the names.
//!
//! The merged text is built here, never by the merge engine. Every version but
//! the merge resolves all its names, and the merge does too unless
//! [`Unit::broken`] says otherwise.
//!
//! Two valid shapes are not generated, because the check reports them:
//! - a type of the same package in another file of the merge, unless the
//!   removing side uses the name too, which proves that something binds it;
//! - `case NAME` of an enum's constant that is called like the lost static
//!   import, even in a merge where only one side changed anything.
//!
//! The check documents that it can't see what a class inherits, and that any
//! wildcard import may bind any name, so neither is held against it here.
use std::collections::{BTreeMap, BTreeSet};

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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Remover,
    Adder,
    Merged,
}
use Version::*;

const VERSIONS: [Version; 4] = [Base, Remover, Adder, Merged];

impl Version {
    /// Whether this version has what `by` added (`Base`: it was always there).
    fn has(self, by: Version) -> bool {
        by == Base || self == by || self == Merged
    }
}

/// What a name stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Type,
    /// A static method.
    Method,
    /// A static field.
    Constant,
}
use Kind::*;

const KINDS: [Kind; 3] = [Type, Method, Constant];

impl Kind {
    fn names(self) -> [&'static str; 3] {
        match self {
            Type => ["Codec", "Frame", "Tag"],
            Method => ["run", "max", "of"],
            Constant => ["limit", "MAX_SIZE", "ZERO"],
        }
    }

    /// Where the names are imported from.
    fn scopes(self) -> [&'static str; 3] {
        match self {
            Type => ["com.acme", "java.lang.reflect", "com.acme.Outer"],
            Method | Constant => ["com.acme.Util", "java.lang.Math", "com.acme.Outer.Util"],
        }
    }

    fn forms(self, bound: bool) -> &'static [&'static str] {
        if bound {
            self.bound_forms()
        } else {
            self.free_forms()
        }
    }

    /// Class members that need an import of `$`. `%` is a fresh name.
    fn free_forms(self) -> &'static [&'static str] {
        match self {
            Type => &[
                "void %($ c) {}",
                "$ %() { return null; }",
                "void %() { $ c = null; }",
                "Object %() { return new $(); }",
                "void %(java.util.List<$> c) {}",
                "void %() { $.open(); }",
                "void %() { this.wrap($::new); }",
                "Object %(Object o) { return ($) o; }",
                "boolean %(Object o) { return o instanceof $; }",
                "@$ void %() {}",
                "@$(1) void %() {}",
                "Object %() { return $.class; }",
                "void %() throws $ {}",
                "void %() { try { this.go(); } catch ($ e) {} }",
                "static class % extends $ {}",
                "$[] %;",
                "<T extends $> void %() {}",
                "$.Inner %;",
            ],
            Method => &[
                "void %() { $(); }",
                "int %() { return $(1, 2) + 1; }",
                "void %() { this.wrap($()); }",
                "void %() { this.wrap(() -> $()); }",
                "void %() { $().close(); }",
                "int % = $();",
                // A variable never hides a method.
                "void %(int $) { $(); }",
            ],
            Constant => &[
                "int %() { return $; }",
                "void %() { this.wrap($); }",
                "int % = $ + 1;",
                "void %() { $.close(); }",
                "@Deprecated(since = $) void %() {}",
                "int %(int[] a) { return a[$]; }",
                "void %(int v) { switch (v) { case $: break; } }",
                // Out of the local's scope.
                "int %() { { int $ = 1; } return $; }",
            ],
        }
    }

    /// Class members that name `$`, but never as an import. `^` is the scope
    /// it is imported from.
    fn bound_forms(self) -> &'static [&'static str] {
        match self {
            Type => &[
                "void %(^.$ c) {}",
                "Object %() { return new ^.$(); }",
                "void %() { ^.$.open(); }",
                "@^.$ void %() {}",
                "<$> void %($ c) {}",
                "<$> $ %() { return null; }",
                "static class %<$> { $ v; }",
                "void %() { class $ {} $ c = null; }",
                "void %(int $) { this.wrap($); }",
                "String %() { return \"$\"; } // $",
                "static class % { void $() {} }",
            ],
            Method => &[
                "void %() { ^.$(); }",
                "void %(Runnable r) { r.$(); }",
                "void %(Runnable r) { this.wrap(r::$); }",
                "int %() { int $ = 1; return $; }",
                "void %() { new Object() { void $() {} void go() { $(); } }; }",
                "String %() { return \"$()\"; } // $()",
                "static class % { void $() { $(); } }",
                "static class % { int $; }",
            ],
            Constant => &[
                "int %() { return ^.$; }",
                "int %() { int $ = 1; return $; }",
                "int %(int $) { return $; }",
                "void %() { this.wrap($ -> $); }",
                "void %() { this.wrap((int $) -> { return $; }); }",
                "void %() { for (int $ = 0; $ < 9; $++) {} }",
                "void %(int[] a) { for (int $ : a) { this.wrap($); } }",
                "void %() { try { this.go(); } catch (Error $) { this.wrap($); } }",
                "void %() { try (R $ = this.open()) { this.wrap($); } }",
                "void %(Object o) { if (o instanceof String $) { this.wrap($); } }",
                "String %() { return \"$\"; } // $",
                "static class % { int $; int get() { return $; } }",
                "static class % { void $() {} }",
            ],
        }
    }
}

/// What the merge has for a name once its import is gone.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Provider {
    Nothing,
    /// A nested type, or a method or field of the class, which `by` adds.
    Member(Version),
    /// The remover's own type in the same file.
    TopLevel,
    /// The remover imports the name from somewhere else.
    Rebound,
    /// A type of the same package in another file, which the remover uses too.
    /// The merge has that file only if `seen`.
    Package { seen: bool },
    /// The import named a type of the file's own package.
    OwnPackage,
    /// The import named a type of `java.lang`.
    JavaLang,
}

#[derive(Clone, Copy, Debug)]
struct Use {
    form: usize,
    /// One of the bound forms.
    bound: bool,
}

#[derive(Clone, Debug)]
struct Subject {
    kind: Kind,
    name: &'static str,
    scope: &'static str,
    removed: bool,
    provider: Provider,
    /// A use in base, which the remover drops with the import.
    existing: Option<usize>,
    /// A bound mention that is no new use, and who adds it.
    decoy: Option<(usize, Version)>,
    /// What the adder adds.
    uses: Vec<Use>,
}

impl Subject {
    fn member(&self, forms: &[&str], form: usize, id: String) -> String {
        let form = forms[form % forms.len()];
        let text = form
            .replace('^', self.scope)
            .replace('%', &id)
            .replace('$', self.name);
        format!("    {text}\n\n")
    }

    fn import_from(&self, scope: &str) -> String {
        let keyword = if self.kind == Type { "" } else { "static " };
        format!("import {keyword}{scope}.{};\n", self.name)
    }

    fn free_uses(&self) -> usize {
        self.uses.iter().filter(|u| !u.bound).count()
    }
}

/// One Java file with a class `Main`, in a package of its own.
#[derive(Clone, Debug)]
struct Unit {
    subjects: Vec<Subject>,
    /// Wildcard imports that may provide every name, and who adds them.
    wildcard: Option<Version>,
}

const PACKAGES: [&str; 2] = ["app.core", "app.web"];

impl Unit {
    fn render(&self, package: &str, v: Version) -> String {
        let mut imports = String::from("import java.util.Map;\n");
        let mut members = String::from("    Map<String, String> all;\n\n");
        let mut types = String::new();
        if self.wildcard.is_some_and(|by| v.has(by)) {
            if self.subjects.iter().any(|s| s.kind == Type) {
                imports += "import com.wild.*;\n";
            }
            if self.subjects.iter().any(|s| s.kind != Type) {
                imports += "import static com.wild.Names.*;\n";
            }
        }
        let lost = matches!(v, Remover | Merged);
        for s in &self.subjects {
            let id = |what: &str| format!("{what}_{}", s.name);
            if !(s.removed && lost) {
                imports += &s.import_from(s.scope);
            } else if s.provider == Provider::Rebound {
                imports += &s.import_from("org.other.Alt");
            }
            if let (Some(form), false) = (s.existing, s.removed && lost) {
                members += &s.member(s.kind.free_forms(), form, id("old"));
            }
            if let Some((form, _)) = s.decoy.filter(|(_, by)| v.has(*by)) {
                members += &s.member(s.kind.bound_forms(), form, id("decoy"));
            }
            match s.provider {
                Provider::Member(by) if v.has(by) => {
                    members += &match s.kind {
                        Type => format!("    static class {} {{}}\n\n", s.name),
                        Method => format!("    static int {}() {{ return 1; }}\n\n", s.name),
                        Constant => format!("    static int {} = 1;\n\n", s.name),
                    };
                }
                Provider::TopLevel if lost => types += &format!("\nclass {} {{}}\n", s.name),
                Provider::Package { .. } if lost => {
                    let form = s.existing.unwrap_or(0);
                    members += &s.member(s.kind.free_forms(), form, id("own"));
                }
                _ => {}
            }
            if matches!(v, Adder | Merged) {
                for (i, u) in s.uses.iter().enumerate() {
                    members += &s.member(s.kind.forms(u.bound), u.form, id(&format!("new{i}")));
                }
            }
        }
        format!("package {package};\n\n{imports}\npublic class Main {{\n{members}}}\n{types}")
    }

    /// The model: the names nothing binds in the merge, and how many uses each
    /// has there.
    fn broken(&self) -> BTreeMap<&'static str, usize> {
        self.subjects
            .iter()
            .filter(|s| s.removed && s.provider == Provider::Nothing && self.wildcard.is_none())
            .map(|s| (s.name, s.free_uses()))
            .filter(|(_, n)| *n > 0)
            .collect()
    }

    /// Whether the adder names something whose import is gone.
    fn mentions_a_lost_name(&self) -> bool {
        self.subjects.iter().any(|s| s.removed && !s.uses.is_empty())
    }
}

#[derive(Clone, Debug)]
struct Case {
    units: Vec<Unit>,
    remover: MergeSide,
}

/// A path and its four versions.
type Files = Vec<(String, [String; 4])>;

impl Case {
    fn files(&self) -> Files {
        let mut out = Vec::new();
        for (unit, package) in self.units.iter().zip(PACKAGES) {
            let dir = format!("src/main/java/{}", package.replace('.', "/"));
            let texts = VERSIONS.map(|v| unit.render(package, v));
            out.push((format!("{dir}/Main.java"), texts));
            for s in &unit.subjects {
                if matches!(s.provider, Provider::Package { seen: true }) {
                    let text = format!("package {package};\n\npublic class {} {{}}\n", s.name);
                    let texts = VERSIONS.map(|_| text.clone());
                    out.push((format!("{dir}/{}.java", s.name), texts));
                }
            }
        }
        out
    }

    /// The findings the model wants, as (path, name, uses).
    fn expected(&self) -> Vec<(String, &'static str, usize)> {
        let mut out = Vec::new();
        for (unit, package) in self.units.iter().zip(PACKAGES) {
            let path = format!("src/main/java/{}/Main.java", package.replace('.', "/"));
            out.extend(unit.broken().into_iter().map(|(s, n)| (path.clone(), s, n)));
        }
        out
    }
}

/// Every finding of any check, with `versions` as ours, theirs and merged.
fn findings(files: &Files, [ours, theirs, merged]: [Version; 3]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, v)| FileVersions {
            path,
            base: &v[Base as usize],
            ours: &v[ours as usize],
            theirs: &v[theirs as usize],
            merged: &v[merged as usize],
        })
        .collect();
    let mut found = check_merge(&versions);
    if let [f] = versions[..] {
        // One file: `check` must agree, but for the path.
        let java = Language::from_name("java").expect("the java pack is registered");
        let mut alone = check(java, f.base, f.ours, f.theirs, f.merged);
        for a in &mut alone {
            a.path = Some(f.path.to_string());
        }
        assert_eq!(alone, found, "`check` and `check_merge` differ");
    }
    found.sort();
    found
}

/// The merge of `files`, with the remover on the side `side`.
fn merge(files: &Files, side: MergeSide) -> Vec<Finding> {
    match side {
        MergeSide::Ours => findings(files, [Remover, Adder, Merged]),
        MergeSide::Theirs => findings(files, [Adder, Remover, Merged]),
    }
}

fn opposite(side: MergeSide) -> MergeSide {
    match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    }
}

/// The finding with ours and theirs swapped.
fn mirrored(mut f: Finding) -> Finding {
    f.side = f.side.map(opposite);
    f.message = f
        .message
        .replace("theirs", "\0")
        .replace("ours", "theirs")
        .replace('\0', "ours");
    f
}

fn authors() -> impl Strategy<Value = Version> {
    prop::sample::select(vec![Base, Remover, Adder])
}

fn providers() -> impl Strategy<Value = Provider> {
    prop_oneof![
        8 => Just(Provider::Nothing),
        2 => authors().prop_map(Provider::Member),
        1 => Just(Provider::TopLevel),
        1 => Just(Provider::Rebound),
        2 => any::<bool>().prop_map(|seen| Provider::Package { seen }),
        1 => Just(Provider::OwnPackage),
        1 => Just(Provider::JavaLang),
    ]
}

fn uses() -> impl Strategy<Value = Use> {
    (forms(), prop::bool::weighted(0.35)).prop_map(|(form, bound)| Use { form, bound })
}

/// An index into a list of forms, modulo its length.
fn forms() -> impl Strategy<Value = usize> {
    any::<u16>().prop_map(usize::from)
}

/// A subject before it has a name: only a type can come from a package.
fn subjects() -> impl Strategy<Value = Subject> {
    (
        prop::sample::select(vec![Type, Type, Method, Constant]),
        0usize..3,
        prop::bool::weighted(0.75),
        providers(),
        prop::option::of(forms()),
        prop::option::weighted(0.4, (forms(), authors())),
        prop::collection::vec(uses(), 0..4),
    )
        .prop_map(
            |(kind, scope, removed, mut provider, existing, decoy, uses)| {
                let of_types = !matches!(
                    provider,
                    Provider::Nothing | Provider::Member(_) | Provider::Rebound
                );
                if !removed || (of_types && kind != Type) {
                    provider = Provider::Nothing;
                }
                Subject {
                    kind,
                    name: "",
                    scope: match provider {
                        Provider::JavaLang => "java.lang",
                        _ => kind.scopes()[scope],
                    },
                    removed,
                    provider,
                    existing,
                    decoy,
                    uses,
                }
            },
        )
}

fn units() -> impl Strategy<Value = Unit> {
    (
        prop::collection::vec(subjects(), 1..4),
        0usize..3,
        prop::option::weighted(0.15, authors()),
    )
        .prop_map(|(mut subjects, first, wildcard)| {
            // At most three subjects, so every name is used once.
            for (i, s) in subjects.iter_mut().enumerate() {
                s.name = match s.provider {
                    Provider::JavaLang => ["String", "Record", "Iterable"][i],
                    _ => s.kind.names()[(first + i) % 3],
                };
            }
            Unit { subjects, wildcard }
        })
}

fn cases() -> impl Strategy<Value = Case> {
    (prop::collection::vec(units(), 1..=2), any::<bool>()).prop_map(|(mut units, ours)| {
        for (unit, package) in units.iter_mut().zip(PACKAGES) {
            for s in &mut unit.subjects {
                if s.provider == Provider::OwnPackage {
                    s.scope = package;
                }
            }
        }
        Case {
            units,
            remover: if ours {
                MergeSide::Ours
            } else {
                MergeSide::Theirs
            },
        }
    })
}

fn context(files: &Files, found: &[Finding]) -> String {
    let mut out = format!("{found:#?}\n");
    for (path, versions) in files {
        for (label, text) in ["base", "remover", "adder", "merged"].iter().zip(versions) {
            out += &format!("--- {path} {label}\n{text}");
        }
    }
    out
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn lost_names_are_reported_once_and_bound_ones_never(c in cases()) {
        let files = c.files();
        let found = merge(&files, c.remover);
        let expected = c.expected();
        let got: Vec<_> = found
            .iter()
            .map(|f| (f.path.clone().unwrap_or_default(), f.symbol.as_str()))
            .collect();
        let want: Vec<_> = expected.iter().map(|(p, s, _)| (p.clone(), *s)).collect();
        let ctx = context(&files, &found);
        prop_assert_eq!(got, want, "{}", ctx);
        for (f, (_, name, n)) in found.iter().zip(&expected) {
            let uses = if *n == 1 { "use" } else { "uses" };
            prop_assert!(
                f.kind == FindingKind::BrokenReference
                    && f.side == Some(c.remover)
                    && f.message.contains(&format!("removed the import of `{name}`"))
                    && f.message.contains(&format!("added {n} {uses} of it")),
                "expected {expected:?}\n{ctx}"
            );
        }
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let files = c.files();
        let found = merge(&files, c.remover);
        let mut swapped: Vec<Finding> = merge(&files, opposite(c.remover))
            .into_iter()
            .map(mirrored)
            .collect();
        swapped.sort();
        prop_assert_eq!(&found, &swapped, "{}", context(&files, &found));
    }

    #[test]
    fn one_sided_merges_have_no_finding(c in cases()) {
        let files = c.files();
        for side in [Remover, Adder] {
            for versions in [[side, Base, side], [Base, side, side]] {
                let found = findings(&files, versions);
                prop_assert!(found.is_empty(), "{versions:?}\n{}", context(&files, &found));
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
    let java = Language::from_name("java").expect("the java pack is registered");
    const CASES: usize = 512;
    let mut broken = 0;
    let mut near_misses = 0;
    let mut sides = [0; 2];
    // Cases with a finding in the first file, and in the second.
    let mut in_file = [0; 2];
    // The forms of the uses that are reported, and of the bound ones whose
    // import is gone while nothing else provides the name.
    let mut lost_forms = BTreeSet::new();
    let mut hidden_forms = BTreeSet::new();
    // New uses that only a provider saves.
    let mut provided = BTreeMap::<String, usize>::new();
    let mut wildcards = [0; 3];
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let files = c.files();
        for text in files.iter().flat_map(|(_, versions)| versions) {
            // The check is silent on a file that does not parse.
            assert!(parse_entities(java, text).is_ok(), "{text}");
        }
        let found = merge(&files, c.remover);
        if c.expected().is_empty() {
            near_misses += usize::from(c.units.iter().any(Unit::mentions_a_lost_name));
        } else {
            broken += usize::from(!found.is_empty());
            sides[usize::from(c.remover == MergeSide::Ours)] += 1;
        }
        for (i, unit) in c.units.iter().enumerate() {
            in_file[i] += usize::from(!unit.broken().is_empty());
            for s in unit.subjects.iter().filter(|s| s.removed) {
                if let Some(by) = unit.wildcard {
                    wildcards[by as usize] += usize::from(s.free_uses() > 0);
                } else if s.provider == Provider::Nothing {
                    for u in &s.uses {
                        let forms = s.kind.forms(u.bound);
                        let reached = if u.bound {
                            &mut hidden_forms
                        } else {
                            &mut lost_forms
                        };
                        reached.insert((s.kind as usize, u.form % forms.len()));
                    }
                } else if s.free_uses() > 0 {
                    *provided.entry(format!("{:?}", s.provider)).or_default() += 1;
                }
            }
        }
    }
    eprintln!(
        "broken {broken}, near misses {near_misses}, sides {sides:?}, in file {in_file:?}, \
         lost forms {}, hidden forms {}, provided {provided:?}, wildcards {wildcards:?}",
        lost_forms.len(),
        hidden_forms.len()
    );
    assert!(broken >= CASES / 10 && near_misses >= CASES / 10);
    assert!(sides.iter().chain(&in_file).all(|n| *n >= 20));
    let all = |bound| KINDS.iter().map(|k| k.forms(bound).len()).sum::<usize>();
    assert_eq!(lost_forms.len(), all(false));
    assert_eq!(hidden_forms.len(), all(true));
    // Three authors of a member, two kinds of package type, and four more.
    assert_eq!(provided.len(), 9);
    assert!(provided.values().chain(&wildcards).all(|n| *n >= 5));
}
