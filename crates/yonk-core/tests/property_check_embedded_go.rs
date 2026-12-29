//! Check calls of a Go struct's lost embedded lock (`checks/fields.rs`, "A
//! lost embedded lock") against a model of Go's method promotion: one side
//! removes an embedded `sync.Mutex` or `sync.RWMutex`, the other side adds
//! calls of `Lock`, `Unlock` and `RLock`.
//!
//! Every version but the merge is valid Go, and the merge is too unless
//! [`Case::broken`] says otherwise. Two shapes that do not compile are not
//! generated, because the check stays silent on them: a call of `Unlock` on
//! a struct that got only a `Lock` of its own, and a call of `RLock` after an
//! `RWMutex` became a `Mutex`. `checks::check` never runs this check, which
//! needs the file's path, so everything goes through `check_merge`.
use std::collections::BTreeSet;

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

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

const TYPES: usize = 0;
const FAR: usize = 2;
/// The struct's file, another file of its package, and another package.
const PATHS: [&str; 3] = ["pkg/store/types.go", "pkg/store/use.go", "srv/api/api.go"];

/// In the order of a finding's list. A `Mutex` has the first and the last.
const METHODS: [&str; 3] = ["Lock", "RLock", "Unlock"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Remover,
    Adder,
    Merged,
}
use Version::*;

/// Another type to embed that has the lock methods.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Embed {
    /// A struct that embeds a lock itself.
    Guard,
    GuardPointer,
    /// A struct with methods of its own.
    Gate,
    /// The interface of `sync`, without `RLock`.
    Locker,
}

impl Embed {
    fn line(self) -> &'static str {
        match self {
            Embed::Guard => "Guard",
            Embed::GuardPointer => "*Guard",
            Embed::Gate => "Gate",
            Embed::Locker => "sync.Locker",
        }
    }
}

/// What gives the struct the methods in the merge.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Provider {
    Nothing,
    /// The struct's own methods, the first `count` of `Lock`, `Unlock` and
    /// `RLock`, which `by` adds (`Base`: they were always there).
    Own {
        by: Version,
        count: usize,
        file: usize,
    },
    /// The remover embeds this instead of the lock.
    Swapped(Embed),
    /// The struct embeds `Guard` in every version, below the lock.
    Beside(Embed),
    /// The merge resolution kept the lock.
    Kept,
}

const OWN_METHODS: [&str; 3] = ["Lock", "Unlock", "RLock"];

/// What a new call is made on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum On {
    Pointer,
    Value,
    /// `a, x *T`
    Second,
    Receiver,
    /// The named mutex field: `x.Mu.Lock()`.
    Named,
    /// `x := locks.Open()`, from outside the merge.
    Unknown,
    /// The same in a block, where it hides a parameter `x *T`.
    Shadowed,
    /// A type with the struct's name, from outside the merge.
    Foreign,
    /// A struct that keeps its lock.
    Other,
    /// The struct, but the merge resolution uses the named field.
    Adapted,
    /// The struct, but the merge resolution dropped the call.
    Dropped,
}

const DIRECT: [On; 4] = [On::Pointer, On::Value, On::Second, On::Receiver];
const INDIRECT: [On; 7] = [
    On::Named,
    On::Unknown,
    On::Shadowed,
    On::Foreign,
    On::Other,
    On::Adapted,
    On::Dropped,
];

const CALL_FORMS: usize = 6;

/// A function with one call, which the adder adds.
#[derive(Clone, Debug)]
struct Use {
    on: On,
    method: &'static str,
    form: usize,
    /// Index into `PATHS`.
    file: usize,
}

impl Use {
    fn render(&self, i: usize, c: &Case, version: Version) -> String {
        let (x, name) = (c.var, c.name);
        let ty = if self.file == FAR {
            format!("{}.{name}", c.far_name())
        } else {
            name.to_string()
        };
        let (receiver, param) = match self.on {
            On::Receiver => (format!("({x} *{ty}) "), String::new()),
            On::Value => (String::new(), format!(", {x} {ty}")),
            On::Second => (String::new(), format!(", other, {x} *{ty}")),
            On::Unknown => Default::default(),
            On::Foreign => (String::new(), format!(", {x} *locks.{name}")),
            On::Other => (
                String::new(),
                format!(", {x} *{}", ty.replace(name, "Steady")),
            ),
            _ => (String::new(), format!(", {x} *{ty}")),
        };
        let field = self.on == On::Named || (self.on == On::Adapted && version == Merged);
        let m = format!("{x}{}.{}", if field { ".Mu" } else { "" }, self.method);
        let mut body = match self.form {
            0 => format!("\t{m}()\n"),
            1 => format!("\tdefer {m}()\n"),
            2 => format!("\tfunc() {{ {m}() }}()\n"),
            3 => format!("\tcall := {m}\n\tcall()\n"),
            4 => format!("\tif on {{\n\t\t{m}()\n\t}}\n"),
            _ => format!("\tgo {m}()\n"),
        };
        match self.on {
            On::Unknown => body = format!("\t{x} := locks.Open()\n{body}"),
            On::Shadowed => {
                body = format!("\t{x}.N++\n\tif on {{\n\t{x} := locks.Open()\n{body}\t}}\n");
            }
            On::Dropped if version == Merged => body = format!("\t{x}.N++\n"),
            _ => {}
        }
        format!("func {receiver}Hold{i}(on bool{param}) {{\n{body}}}\n")
    }
}

#[derive(Clone, Debug)]
struct Case {
    name: &'static str,
    var: &'static str,
    /// An `RWMutex`.
    rw: bool,
    /// Embedded as a pointer.
    pointer: bool,
    /// The lock comes after this many fields.
    at: usize,
    provider: Provider,
    remover: MergeSide,
    /// The remover adds a named mutex field, if there is none.
    moved: bool,
    /// Base has a function that locks the struct; the remover rewrites it.
    existing: bool,
    /// Base has the files of the uses.
    old_files: bool,
    /// The other package imports the struct's under another name.
    alias: bool,
    uses: Vec<Use>,
}

impl Case {
    fn far_name(&self) -> &'static str {
        if self.alias {
            "st"
        } else {
            "store"
        }
    }

    fn has(&self, on: On) -> bool {
        self.uses.iter().any(|u| u.on == on)
    }

    fn render_struct(&self, version: Version) -> String {
        let removed = matches!(version, Remover | Merged);
        let mut fields = vec!["N int".to_string(), "Label string".into()];
        let named = self.has(On::Named);
        if named || (removed && (self.moved || self.has(On::Adapted))) {
            fields.push("Mu sync.RWMutex".into());
        }
        if !removed || (version == Merged && self.provider == Provider::Kept) {
            let lock = format!(
                "{}sync.{}",
                if self.pointer { "*" } else { "" },
                if self.rw { "RWMutex" } else { "Mutex" }
            );
            fields.insert(self.at, lock);
        }
        match self.provider {
            Provider::Swapped(e) if removed => fields.insert(self.at, e.line().into()),
            Provider::Beside(e) => fields.push(e.line().into()),
            _ => {}
        }
        let body: String = fields.iter().map(|f| format!("\t{f}\n")).collect();
        format!("type {} struct {{\n{body}}}\n", self.name)
    }

    fn render(&self, version: Version, file: usize) -> String {
        let (x, name) = (self.var, self.name);
        let mut decls = Vec::new();
        if file == TYPES {
            decls.push(self.render_struct(version));
            decls.push("type Steady struct {\n\tsync.RWMutex\n\tN int\n}\n".into());
            decls.push("type Guard struct {\n\tsync.RWMutex\n}\n".into());
            decls.push("type Gate struct {\n\tn int\n}\n".into());
            decls.extend(METHODS.map(|m| format!("func (g *Gate) {m}() {{ g.n++ }}\n")));
            if self.existing {
                let (lock, unlock) = match version {
                    Base | Adder => (format!("\t{x}.Lock()\n"), format!("\t{x}.Unlock()\n")),
                    Remover | Merged => Default::default(),
                };
                decls.push(format!(
                    "func touch({x} *{name}) {{\n{lock}\t{x}.N++\n{unlock}}}\n"
                ));
            }
        } else if self.old_files {
            decls.push("func idle() {}\n".into());
        }
        match self.provider {
            Provider::Own { by, count, file: f }
                if f == file && (by == Base || by == version || version == Merged) =>
            {
                decls.extend(
                    OWN_METHODS[..count]
                        .iter()
                        .map(|m| format!("func ({x} *{name}) {m}() {{ {x}.N++ }}\n")),
                );
            }
            _ => {}
        }
        if matches!(version, Adder | Merged) {
            for (i, u) in self.uses.iter().enumerate() {
                if u.file == file {
                    decls.push(u.render(i, self, version));
                }
            }
        }
        if decls.is_empty() {
            return String::new(); // No such file yet.
        }
        let body = decls.join("\n");
        let mut head = format!("package {}\n\n", if file == FAR { "api" } else { "store" });
        // Go rejects an unused import.
        for (used, import) in [
            ("sync.", "\"sync\"".to_string()),
            ("locks.", "\"example.com/ext/locks\"".into()),
            ("store.", "\"example.com/m/pkg/store\"".into()),
            ("st.", "st \"example.com/m/pkg/store\"".into()),
        ] {
            if body.contains(used) {
                head += &format!("import {import}\n");
            }
        }
        format!("{head}\n{body}")
    }

    /// Base, remover, adder and merge of each file.
    fn files(&self) -> [[String; 4]; 3] {
        [0, 1, 2].map(|file| [Base, Remover, Adder, Merged].map(|v| self.render(v, file)))
    }

    /// The model: the methods called in each merged file on a value of the
    /// struct, when neither the struct nor what it embeds has them.
    fn broken(&self) -> [BTreeSet<&'static str>; 3] {
        let mut out = [(); 3].map(|()| BTreeSet::new());
        if self.provider == Provider::Nothing {
            for u in self.uses.iter().filter(|u| DIRECT.contains(&u.on)) {
                out[u.file].insert(u.method);
            }
        }
        out
    }

    fn is_broken(&self) -> bool {
        self.broken().iter().any(|m| !m.is_empty())
    }
}

/// The findings of a merge, which are all from the check under test: nothing
/// else is wrong with any version.
fn findings(files: &[[String; 4]; 3], [ours, theirs, merged]: [Version; 3]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = PATHS
        .iter()
        .zip(files)
        .map(|(path, v)| FileVersions {
            path,
            base: &v[Base as usize],
            ours: &v[ours as usize],
            theirs: &v[theirs as usize],
            merged: &v[merged as usize],
        })
        .collect();
    let mut found = check_merge(&versions);
    found.sort();
    found
}

/// The merge of `c`, with the remover on the side `side`.
fn merge(files: &[[String; 4]; 3], side: MergeSide) -> Vec<Finding> {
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

fn providers() -> impl Strategy<Value = Provider> {
    let own = (
        prop::sample::select(vec![Base, Remover, Adder]),
        1..=OWN_METHODS.len(),
        0..FAR,
    )
        .prop_map(|(by, count, file)| Provider::Own { by, count, file });
    let swapped = prop::sample::select(vec![
        Embed::Guard,
        Embed::GuardPointer,
        Embed::Gate,
        Embed::Locker,
    ]);
    let beside = prop::sample::select(vec![Embed::Guard, Embed::GuardPointer]);
    prop_oneof![
        12 => Just(Provider::Nothing),
        3 => own,
        3 => swapped.prop_map(Provider::Swapped),
        1 => beside.prop_map(Provider::Beside),
        1 => Just(Provider::Kept),
    ]
}

fn uses() -> impl Strategy<Value = (On, usize, usize, usize)> {
    (
        prop_oneof![
            1 => prop::sample::select(DIRECT.to_vec()),
            2 => prop::sample::select(INDIRECT.to_vec()),
        ],
        0usize..6, // A multiple of every number of methods.
        0..CALL_FORMS,
        0..PATHS.len(),
    )
}

fn cases() -> impl Strategy<Value = Case> {
    (
        prop::sample::select(vec!["Cache", "Table", "LockSet"]),
        prop::sample::select(vec!["c", "tbl", "lock"]),
        (any::<bool>(), prop::bool::weighted(0.2), 0usize..3),
        providers(),
        any::<bool>(),
        (any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>()),
        prop::collection::vec(uses(), 1..5),
    )
        .prop_map(
            |(
                name,
                var,
                (rw, pointer, at),
                provider,
                ours,
                (moved, existing, old_files, alias),
                uses,
            )| {
                // Methods that both the lock and the provider have.
                let methods: Vec<&'static str> = METHODS
                    .into_iter()
                    .filter(|m| rw || *m != "RLock")
                    .filter(|m| match provider {
                        Provider::Own { count, .. } => OWN_METHODS[..count].contains(m),
                        Provider::Swapped(Embed::Locker) => *m != "RLock",
                        _ => true,
                    })
                    .collect();
                let uses = uses
                    .into_iter()
                    .map(|(on, method, form, file)| Use {
                        // A method is declared in its type's package.
                        on: match on {
                            On::Receiver if file == FAR => On::Pointer,
                            on => on,
                        },
                        method: methods[method % methods.len()],
                        form,
                        file,
                    })
                    .collect();
                Case {
                    name,
                    var,
                    rw,
                    pointer,
                    at,
                    provider,
                    remover: if ours {
                        MergeSide::Ours
                    } else {
                        MergeSide::Theirs
                    },
                    moved,
                    existing,
                    old_files,
                    alias,
                    uses,
                }
            },
        )
}

fn context(files: &[[String; 4]; 3], found: &[Finding]) -> String {
    let mut out = format!("{found:#?}\n");
    for (path, versions) in PATHS.iter().zip(files) {
        for (label, text) in ["base", "remover", "adder", "merged"].iter().zip(versions) {
            out += &format!("--- {path} {label}\n{text}");
        }
    }
    out
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn lost_locks_are_reported_once_and_valid_calls_never(c in cases()) {
        let files = c.files();
        let found = merge(&files, c.remover);
        let ctx = context(&files, &found);
        // One finding for each file with a broken call, named after the first
        // method; the message lists them all.
        let expected: Vec<_> = PATHS
            .into_iter()
            .zip(c.broken())
            .filter(|(_, methods)| !methods.is_empty())
            .collect();
        prop_assert_eq!(found.len(), expected.len(), "expected {:?}\n{}", expected, ctx);
        for (f, (path, methods)) in found.iter().zip(&expected) {
            let list: Vec<String> = methods.iter().map(|m| format!("`{m}`")).collect();
            let symbol = format!("{}.{}", c.name, methods.first().unwrap());
            prop_assert!(
                f.path.as_deref() == Some(*path)
                    && f.kind == FindingKind::BrokenReference
                    && f.symbol == symbol
                    && f.side == Some(c.remover)
                    && f.message.contains("removed the embedded")
                    && f.message.contains(&format!(" uses {} on it", list.join(", "))),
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
    const CASES: usize = 512;
    let mut reported = 0;
    let mut in_file = [0; 3];
    let mut near_misses = 0;
    // Broken calls by lock (`Mutex`, `RWMutex`), and what else they cover.
    let mut locks = [0; 2];
    let mut sides = [0; 2];
    let mut broken_shapes = BTreeSet::new();
    // Valid cases, by what makes a call valid.
    let mut own = [0; 3];
    let mut swapped = [0; 4];
    let mut beside = 0;
    let mut kept = 0;
    let mut indirect = [0; INDIRECT.len()];
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let found = merge(&c.files(), c.remover);
        let direct: Vec<&Use> = c.uses.iter().filter(|u| DIRECT.contains(&u.on)).collect();
        if c.is_broken() {
            reported += usize::from(!found.is_empty());
            locks[usize::from(c.rw)] += 1;
            sides[usize::from(c.remover == MergeSide::Ours)] += 1;
            for (n, path) in in_file.iter_mut().zip(PATHS) {
                *n += usize::from(found.iter().any(|f| f.path.as_deref() == Some(path)));
            }
            broken_shapes.extend(direct.iter().map(|u| (u.on, u.method)));
            continue;
        }
        // The lock is gone and the merge has a call that looks broken.
        let looks = |u: &Use| u.on != On::Dropped;
        near_misses += usize::from(c.provider != Provider::Kept && c.uses.iter().any(looks));
        if c.provider == Provider::Nothing {
            for (n, on) in indirect.iter_mut().zip(INDIRECT) {
                *n += usize::from(c.has(on));
            }
        } else if !direct.is_empty() {
            match c.provider {
                Provider::Own { by, .. } => own[by as usize] += 1,
                Provider::Swapped(e) => swapped[e as usize] += 1,
                Provider::Beside(_) => beside += 1,
                Provider::Kept => kept += 1,
                Provider::Nothing => unreachable!(),
            }
        }
    }
    eprintln!(
        "reported {reported}, in file {in_file:?}, near misses {near_misses}, locks {locks:?}, \
         sides {sides:?}, broken shapes {broken_shapes:?}, own {own:?}, swapped {swapped:?}, \
         beside {beside}, kept {kept}, indirect {indirect:?}"
    );
    assert!(reported >= CASES / 10 && near_misses >= CASES / 10);
    assert!(in_file.iter().chain(&locks).chain(&sides).all(|n| *n >= 20));
    assert_eq!(broken_shapes.len(), DIRECT.len() * METHODS.len());
    assert!(own.iter().chain(&swapped).all(|n| *n >= 3));
    assert!(beside >= 3 && kept >= 3);
    assert!(indirect.iter().all(|n| *n >= 10));
}
