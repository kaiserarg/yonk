//! Check the cross-file pass of `checks::check_merge` against a model: one side
//! renames, deletes or moves functions and updates every use it knows, the
//! other side adds uses. A broken reference must be reported exactly in the
//! merged files that use an old name no merged file defines, and in those that
//! import a moved TypeScript or Python function by name from the file it left,
//! or a Python module whose file was moved as a whole, and in those with a new
//! read `module.name` of a TypeScript or Python function that left the module.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use proptest::{
    prelude::*,
    sample::Index,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Lang {
    Ts,
    Python,
    Go,
}
use Lang::*;

/// File `i` of a merge is the module `MODULES[i]`.
const MODULES: [&str; 4] = ["orders", "prices", "users", "report"];
/// Definition `i`: its name in base and the one a rename gives it. The old
/// name is part of the new one, so only whole names may count.
const NAMES: [(&str, &str); 4] = [
    ("Fetch", "FetchAll"),
    ("Store", "KeepStore"),
    ("Total", "Total2"),
    ("Parse", "Parse_line"),
];
/// Ways a caller uses `$F`, by language.
const FORMS: [[&str; 3]; 3] = [
    ["keep($F(x));", "keep([x].map($F));", "keep($F($F(x)));"],
    ["keep($F(x))", "keep(map($F, [x]))", "keep($F($F(x)))"],
    ["keep($F(x))", "each(x, $F)", "keep($F($F(x)))"],
];

/// What the removing side does with a definition.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Leave,
    Rename,
    Delete,
    /// To another file.
    Move(usize),
}

/// A use of definition `def`, written for a version that has it in `home`.
#[derive(Clone, Debug)]
struct Use {
    def: usize,
    /// By its new name.
    renamed: bool,
    home: usize,
    form: usize,
}

impl Use {
    fn name(&self) -> &'static str {
        name(self.def, self.renamed)
    }
}

fn name(def: usize, renamed: bool) -> &'static str {
    let (old, new) = NAMES[def];
    if renamed {
        new
    } else {
        old
    }
}

/// A function `caller_<id>` that uses definitions.
#[derive(Clone, Debug)]
struct Caller {
    id: usize,
    file: usize,
    uses: Vec<Use>,
}

/// A use the other side adds.
#[derive(Clone, Debug)]
struct Add {
    def: usize,
    form: usize,
    /// In this caller of base, else in a new one in `file`.
    caller: Option<usize>,
    file: usize,
    /// The merged text has it adapted to what the removing side did.
    adapted: bool,
}

#[derive(Clone, Debug)]
struct Case {
    lang: Lang,
    files: usize,
    /// Uses are `module.name`, not a name imported by itself (TypeScript and
    /// Python) or shared by the package (Go).
    qualified: bool,
    /// Every file names every definition in a comment and a string.
    mentioned: bool,
    /// The file of each definition in base.
    homes: Vec<usize>,
    ops: Vec<Op>,
    /// The file the merged text defines the old name in again, for each
    /// definition: a renamed or deleted one, or its old file for a moved one.
    restored: Vec<Option<usize>>,
    callers: Vec<Caller>,
    adds: Vec<Add>,
    remover: MergeSide,
}

/// (file, name, module): what a file imports. The name is empty for a whole
/// module.
type Imports = BTreeSet<(usize, &'static str, usize)>;

#[derive(Clone, Debug)]
struct Version {
    /// (file, definition, by its new name)
    defs: BTreeSet<(usize, usize, bool)>,
    callers: Vec<Caller>,
    imports: Imports,
}

impl Case {
    fn removed(&self, def: usize) -> bool {
        matches!(self.ops[def], Op::Rename | Op::Delete)
    }

    /// The imports the uses need, only of the definitions `of`.
    fn needed(&self, callers: &[Caller], of: impl Fn(usize) -> bool) -> Imports {
        let mut out = Imports::new();
        for c in callers {
            for u in c.uses.iter().filter(|u| of(u.def) && u.home != c.file) {
                let name = if self.qualified { "" } else { u.name() };
                out.insert((c.file, name, u.home));
            }
        }
        out
    }

    fn base(&self) -> Version {
        let defs = self.homes.iter().enumerate();
        Version {
            defs: defs.map(|(def, file)| (*file, def, false)).collect(),
            callers: self.callers.clone(),
            imports: self.needed(&self.callers, |_| true),
        }
    }

    /// The use as the removing side leaves it; `None` for a deleted definition.
    fn updated(&self, mut u: Use) -> Option<Use> {
        match self.ops[u.def] {
            Op::Leave => {}
            Op::Rename => u.renamed = true,
            Op::Delete => return None,
            Op::Move(to) => u.home = to,
        }
        Some(u)
    }

    fn removing(&self) -> Version {
        let mut v = self.base();
        v.defs.clear();
        for (def, (&home, op)) in self.homes.iter().zip(&self.ops).enumerate() {
            match op {
                Op::Leave => v.defs.insert((home, def, false)),
                Op::Rename => v.defs.insert((home, def, true)),
                Op::Delete => false,
                Op::Move(to) => v.defs.insert((*to, def, false)),
            };
        }
        for c in &mut v.callers {
            let uses = std::mem::take(&mut c.uses);
            c.uses = uses.into_iter().filter_map(|u| self.updated(u)).collect();
        }
        let needed = self.needed(&v.callers, |_| true);
        if self.qualified {
            v.imports.extend(needed); // A module import stays, used or not.
        } else {
            v.imports = needed;
        }
        v
    }

    /// `callers` with the added uses that `write` keeps, as it writes them.
    fn with_adds(
        &self,
        mut callers: Vec<Caller>,
        write: impl Fn(&Add, Use) -> Option<Use>,
    ) -> Vec<Caller> {
        for (i, add) in self.adds.iter().enumerate() {
            let new = Use {
                def: add.def,
                renamed: false,
                home: self.homes[add.def],
                form: add.form,
            };
            let uses = write(add, new);
            match add.caller {
                Some(at) => callers[at].uses.extend(uses),
                None => callers.push(Caller {
                    id: 10 + i,
                    file: add.file,
                    uses: uses.into_iter().collect(),
                }),
            }
        }
        callers
    }

    fn adding(&self) -> Version {
        let mut v = self.base();
        v.callers = self.with_adds(v.callers, |_, u| Some(u));
        v.imports.extend(self.needed(&v.callers, |_| true));
        v
    }

    /// Both sides' edits, then the adapted uses and restored definitions.
    fn merged(&self) -> Version {
        let (base, removing, adding) = (self.base(), self.removing(), self.adding());
        let mut v = removing.clone();
        v.callers = self.with_adds(v.callers, |add, mut u| {
            if add.adapted {
                return self.updated(u);
            }
            u.home = self.restored[u.def].unwrap_or(u.home);
            Some(u)
        });
        // The import lists merge as sets: only the removing side drops any.
        v.imports
            .extend(adding.imports.difference(&base.imports).copied());
        // Who adapts a use or restores a definition corrects the imports too.
        let resolved = |def: usize| {
            self.restored[def].is_some() || self.adds.iter().any(|a| a.def == def && a.adapted)
        };
        if !self.qualified {
            v.imports.retain(|(_, name, _)| {
                let def = NAMES.iter().position(|n| n.0 == *name || n.1 == *name);
                !def.is_some_and(resolved)
            });
        }
        // An import the removing side dropped stays dropped, unless its file
        // has the definition again.
        let dropped = |i: &(usize, &str, usize)| {
            base.imports.contains(i)
                && !removing.imports.contains(i)
                && !(0..self.ops.len())
                    .any(|def| name(def, false) == i.1 && self.restored[def] == Some(i.2))
        };
        let needed = self.needed(&v.callers, resolved);
        v.imports.extend(needed.into_iter().filter(|i| !dropped(i)));
        if self.qualified {
            // So an added module import goes once every use of it is adapted.
            let used = self.needed(&v.callers, |_| true);
            v.imports
                .retain(|i| removing.imports.contains(i) || used.contains(i));
        }
        for (def, file) in self.restored.iter().enumerate() {
            v.defs.extend(file.map(|file| (file, def, false)));
        }
        v
    }

    fn path(&self, file: usize) -> String {
        let m = MODULES[file];
        match (self.lang, self.qualified) {
            (Ts, _) => format!("src/{m}.ts"),
            (Python, _) => format!("pkg/{m}.py"),
            (Go, false) => format!("app/{m}.go"),
            (Go, true) => format!("{m}/{m}.go"),
        }
    }

    /// The text of one file: empty (no such file) without a function in it.
    fn text(&self, v: &Version, file: usize) -> String {
        let defs: Vec<_> = v.defs.iter().filter(|d| d.0 == file).collect();
        let callers: Vec<_> = v.callers.iter().filter(|c| c.file == file).collect();
        let mut out = String::new();
        if defs.is_empty() && callers.is_empty() {
            return out;
        }
        if self.lang == Go {
            let package = if self.qualified { MODULES[file] } else { "app" };
            write!(out, "package {package}\n\n").unwrap();
        }
        for (_, name, home) in v.imports.iter().filter(|i| i.0 == file) {
            let m = MODULES[*home];
            match (self.lang, self.qualified) {
                (Ts, false) => writeln!(out, "import {{ {name} }} from './{m}';"),
                (Ts, true) => writeln!(out, "import * as {m} from './{m}';"),
                (Python, false) => writeln!(out, "from pkg.{m} import {name}"),
                (Python, true) => writeln!(out, "from pkg import {m}"),
                (Go, false) => Ok(()),
                (Go, true) => writeln!(out, "import \"example.com/app/{m}\""),
            }
            .unwrap();
        }
        if self.mentioned {
            let names = NAMES.map(|n| n.0).join(" ");
            out += &match self.lang {
                Ts => format!("\n// {names}\nconst NOTE = '{names}';\n"),
                Python => format!("\n# {names}\nNOTE = '{names}'\n"),
                Go => format!("\n// {names}\nconst note{file} = \"{names}\"\n"),
            };
        }
        let mut function = |name: &str, lines: &[String]| {
            let (head, indent, tail) = match self.lang {
                Ts => (
                    format!("export function {name}(x: string): string {{"),
                    "  ",
                    "  return x;\n}\n",
                ),
                Python => (format!("\ndef {name}(x):"), "    ", "    return x\n"),
                Go => (
                    format!("func {name}(x string) string {{"),
                    "\t",
                    "\treturn x\n}\n",
                ),
            };
            write!(out, "\n{head}\n").unwrap();
            for line in lines {
                writeln!(out, "{indent}{line}").unwrap();
            }
            out += tail;
        };
        for (_, def, renamed) in defs {
            let semi = if self.lang == Ts { ";" } else { "" };
            function(name(*def, *renamed), &[format!("keep({def}){semi}")]);
        }
        for c in callers {
            let line = |u: &Use| {
                let name = match self.qualified && u.home != file {
                    true => format!("{}.{}", MODULES[u.home], u.name()),
                    false => u.name().to_string(),
                };
                FORMS[self.lang as usize][u.form].replace("$F", &name)
            };
            let lines: Vec<_> = c.uses.iter().map(line).collect();
            function(&format!("caller_{}", c.id), &lines);
        }
        out
    }

    fn render(&self) -> Merge {
        let (removing, adding) = (self.removing(), self.adding());
        let (ours, theirs) = match self.remover {
            MergeSide::Ours => (removing, adding),
            MergeSide::Theirs => (adding, removing),
        };
        let versions = [self.base(), ours, theirs, self.merged()];
        let files = (0..self.files)
            .map(|f| (self.path(f), versions.each_ref().map(|v| self.text(v, f))));
        Merge(files.collect())
    }

    /// The model's answer: each merged file that uses an old name which no
    /// merged file defines, with that name and the side that removed it. A
    /// TypeScript or Python import names a file too, so one of a function that
    /// is now in another file is as broken, and so is a Python import of a
    /// module that is gone.
    fn expected(&self) -> Broken {
        let merged = self.merged();
        let defined: BTreeSet<_> = merged.defs.iter().map(|d| name(d.1, d.2)).collect();
        let mut out = Broken::new();
        for c in &merged.callers {
            for u in c.uses.iter().filter(|u| !defined.contains(u.name())) {
                out.insert((self.path(c.file), u.name().into(), Some(self.remover)));
            }
        }
        let stale = self.stale_imports(&merged);
        for (file, name) in stale.into_iter().chain(self.stale_reads(&merged)) {
            out.insert((self.path(file), name.into(), Some(self.remover)));
        }
        out
    }

    /// (file, symbol) of the imports from a file that lacks what they name,
    /// while another file has it. The symbol is the function, or the module if
    /// a Python one was moved as a whole. Go imports no functions.
    fn stale_imports(&self, v: &Version) -> BTreeSet<(usize, &'static str)> {
        let has = |name: &str, file: Option<usize>| {
            v.defs
                .iter()
                .any(|d| self::name(d.1, d.2) == name && file.map_or(true, |f| f == d.0))
        };
        let moved = |name: &str, home: usize| has(name, None) && !has(name, Some(home));
        match self.lang {
            Ts if !self.qualified => v
                .imports
                .iter()
                .filter(|(_, name, home)| moved(name, *home))
                .map(|(file, name, _)| (*file, *name))
                .collect(),
            Python => {
                // A home that uses the name imports it back, so it still has it.
                let mentions = |name: &str, home: usize| {
                    v.imports.iter().any(|i| i.0 == home && i.1 == name)
                        || v.callers
                            .iter()
                            .any(|c| c.file == home && c.uses.iter().any(|u| u.name() == name))
                };
                let (base, removing) = (self.base().imports, self.removing().imports);
                v.imports
                    .iter()
                    .filter(|i| !base.contains(i) && !removing.contains(i))
                    .filter_map(|&(file, name, home)| {
                        if self.module_moved(v, home) {
                            return Some((file, MODULES[home]));
                        }
                        let stale = !self.qualified && moved(name, home) && !mentions(name, home);
                        stale.then_some((file, name))
                    })
                    .collect()
            }
            Ts | Go => BTreeSet::new(),
        }
    }

    /// (file, function) of the reads `module.name` that the adding side added
    /// to a file, of a function that moved out of the module. In Python the
    /// module stays and doesn't mention it; in TypeScript the file had no such
    /// read before.
    fn stale_reads(&self, v: &Version) -> BTreeSet<(usize, &'static str)> {
        let mut out = BTreeSet::new();
        if self.lang == Go || !self.qualified {
            return out;
        }
        let (base, adding) = (self.base(), self.adding());
        for c in &v.callers {
            for u in c.uses.iter().filter(|u| u.home != c.file) {
                let has = |file: usize| v.defs.contains(&(file, u.def, false));
                let stays = v.defs.iter().any(|d| d.0 == u.home)
                    || v.callers.iter().any(|c| c.file == u.home);
                // The bare name: a use in its old home.
                let mentioned = v.callers.iter().any(|c| {
                    c.file == u.home && c.uses.iter().any(|o| o.def == u.def && o.home == u.home)
                });
                let reads = |v: &Version| -> usize {
                    let callers = v.callers.iter().filter(|o| o.file == c.file);
                    let uses = callers.flat_map(|o| &o.uses);
                    uses.filter(|o| o.def == u.def && o.home == u.home)
                        .map(|o| FORMS[self.lang as usize][o.form].matches("$F").count())
                        .sum()
                };
                let clear = match self.lang {
                    Ts => reads(&base) == 0,
                    _ => stays && !mentioned,
                };
                if matches!(self.ops[u.def], Op::Move(_))
                    && !has(u.home)
                    && clear
                    && reads(&adding) > reads(&base)
                {
                    out.insert((c.file, u.name()));
                }
            }
        }
        out
    }

    /// Whether the removing side moved all of file `home` to one new file, so
    /// that `home` is gone from it and from the merged version `v`.
    fn module_moved(&self, v: &Version, home: usize) -> bool {
        let exists = |v: &Version, file: usize| {
            v.defs.iter().any(|d| d.0 == file) || v.callers.iter().any(|c| c.file == file)
        };
        let base = self.base();
        let defs = || (0..self.ops.len()).filter(|def| self.homes[*def] == home);
        defs().next().is_some()
            && !exists(&self.removing(), home)
            && !exists(v, home)
            && (0..self.files)
                .filter(|to| *to != home && !exists(&base, *to))
                .any(|to| defs().all(|def| self.ops[def] == Op::Move(to)))
    }
}

/// (path, symbol, side) of the broken references. A lost import and a lost
/// definition of one name in one file are two findings with different
/// messages, but one break.
type Broken = BTreeSet<(String, String, Option<MergeSide>)>;

/// Path and the base, ours, theirs and merged text of each file.
#[derive(Clone, Debug)]
struct Merge(Vec<(String, [String; 4])>);

impl Merge {
    /// The findings, with version `pick[v]` of each file as version `v`.
    fn check(&self, pick: [usize; 4]) -> Vec<Finding> {
        let files: Vec<_> = self
            .0
            .iter()
            .map(|(path, texts)| {
                let [base, ours, theirs, merged] = pick.map(|v| texts[v].as_str());
                FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                }
            })
            .collect();
        check_merge(&files)
    }

    fn findings(&self) -> Vec<Finding> {
        self.check([0, 1, 2, 3])
    }

    fn broken(&self) -> Broken {
        self.findings()
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .map(|f| (f.path.unwrap_or_default(), f.symbol, f.side))
            .collect()
    }

    fn show(&self) -> String {
        let mut out = String::new();
        for (path, texts) in &self.0 {
            for (version, text) in ["base", "ours", "theirs", "merged"].iter().zip(texts) {
                write!(out, "=== {path} ({version})\n{text}").unwrap();
            }
        }
        out
    }
}

/// The finding with ours and theirs exchanged, also in its message.
fn swapped(mut f: Finding) -> Finding {
    f.side = f.side.map(|s| match s {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    });
    let words = f.message.split(' ').map(|w| match w.trim_end_matches(',') {
        "ours" => w.replace("ours", "theirs"),
        "theirs" => w.replace("theirs", "ours"),
        _ => w.to_string(),
    });
    f.message = words.collect::<Vec<_>>().join(" ");
    f
}

fn cases() -> impl Strategy<Value = Case> {
    let shape = (
        prop::sample::select(vec![Ts, Ts, Python, Go]),
        2usize..5,
        any::<[bool; 3]>(),
    );
    let index = any::<Index>;
    let def = (
        index(),
        0u8..8,
        1usize..4,
        prop::option::weighted(0.25, index()),
    );
    let caller = (
        index(),
        prop::collection::vec((index(), 0usize..3), 1..4),
    );
    let add = (
        index(),
        0usize..3,
        prop::option::of(index()),
        index(),
        prop::bool::weighted(0.3),
    );
    (
        shape,
        prop::collection::vec(def, 1..5),
        prop::collection::vec(caller, 0..4),
        prop::collection::vec(add, 1..5),
    )
        .prop_map(|((lang, files, flags), defs, callers, adds)| {
            let count = defs.len();
            let homes: Vec<_> = defs.iter().map(|d| d.0.index(files)).collect();
            // The first definition always changes.
            let ops: Vec<_> = defs
                .iter()
                .enumerate()
                .map(|(i, d)| match d.1 {
                    0..=2 => Op::Rename,
                    3 | 4 => Op::Delete,
                    5 | 6 => Op::Move((homes[i] + 1 + d.2 % (files - 1)) % files),
                    _ if i == 0 => Op::Rename,
                    _ => Op::Leave,
                })
                .collect();
            let restored = defs
                .iter()
                .zip(&ops)
                .map(|(d, op)| {
                    let file = d.3.map(|at| at.index(files));
                    file.filter(|_| matches!(op, Op::Rename | Op::Delete))
                })
                .collect();
            let callers: Vec<_> = callers
                .into_iter()
                .enumerate()
                .map(|(id, (file, uses))| Caller {
                    id,
                    file: file.index(files),
                    uses: uses
                        .into_iter()
                        .map(|(def, form)| {
                            let def = def.index(count);
                            Use {
                                def,
                                renamed: false,
                                home: homes[def],
                                form,
                            }
                        })
                        .collect(),
                })
                .collect();
            let adds = adds
                .into_iter()
                .map(|(def, form, at, file, adapted)| Add {
                    def: def.index(count),
                    form,
                    caller: at
                        .filter(|_| !callers.is_empty())
                        .map(|at| at.index(callers.len())),
                    file: file.index(files),
                    adapted,
                })
                .collect();
            Case {
                lang,
                files,
                qualified: flags[0],
                mentioned: flags[1],
                homes,
                ops,
                restored,
                callers,
                adds,
                remover: match flags[2] {
                    true => MergeSide::Ours,
                    false => MergeSide::Theirs,
                },
            }
        })
}

/// Damage to one version of one file: cut it at a place, and put a text there.
fn damage() -> impl Strategy<Value = Vec<(Index, usize, Index, bool, String)>> {
    let garbage = prop_oneof![
        2 => Just(String::new()),
        1 => "[(){}\\[\\]'\"`#/*\\\\:;.,=<>\n\t a-zé漢\u{0}]{0,24}",
        1 => Just("<<<<<<< ours\n=======\n>>>>>>> theirs\n".to_string()),
        1 => any::<String>(),
    ];
    let one = (any::<Index>(), 0usize..4, any::<Index>(), any::<bool>(), garbage);
    prop::collection::vec(one, 1..6)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn a_use_is_broken_exactly_when_no_merged_file_defines_it(c in cases()) {
        let merge = c.render();
        prop_assert_eq!(merge.broken(), c.expected(), "{}", merge.show());
    }

    #[test]
    fn adapting_the_uses_or_restoring_the_definitions_clears_it(c in cases()) {
        let mut adapted = c.clone();
        adapted.adds.iter_mut().for_each(|a| a.adapted = true);
        let mut restored = c;
        for def in 0..restored.ops.len() {
            if restored.ops[def] != Op::Leave {
                restored.restored[def].get_or_insert(restored.homes[def]);
            }
        }
        for c in [adapted, restored] {
            let merge = c.render();
            prop_assert_eq!(merge.broken(), Broken::new(), "{}", merge.show());
        }
    }

    #[test]
    fn the_order_of_the_files_does_not_matter(
        (merge, shuffled) in cases().prop_flat_map(|c| {
            let merge = c.render();
            let files = Just(merge.0.clone()).prop_shuffle();
            (Just(merge), files.prop_map(Merge))
        })
    ) {
        prop_assert_eq!(merge.findings(), shuffled.findings(), "{}", merge.show());
    }

    #[test]
    fn swapping_the_sides_changes_only_the_side_named(c in cases()) {
        let merge = c.render();
        let mut back: Vec<_> = merge.check([0, 2, 1, 3]).into_iter().map(swapped).collect();
        back.sort();
        prop_assert_eq!(merge.findings(), back, "{}", merge.show());
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        let merge = c.render();
        for pick in [[0, 1, 0, 1], [0, 0, 1, 1], [0, 2, 0, 2], [0, 0, 2, 2]] {
            prop_assert_eq!(merge.check(pick), [], "{:?}\n{}", pick, merge.show());
        }
    }

    #[test]
    fn damaged_files_never_panic(c in cases(), damage in damage()) {
        let mut merge = c.render();
        for (file, version, at, truncate, garbage) in damage {
            let text = &mut merge.0[file.index(c.files)].1[version];
            let mut at = at.index(text.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            let end = if truncate { text.len() } else { at };
            text.replace_range(at..end, &garbage);
        }
        merge.findings();
    }
}

/// Theirs moves a Python function or its whole module, and ours adds an import
/// from the old place. A whole module rarely moves in the random cases.
#[test]
fn python_imports_from_the_old_place() {
    let add = |def, file, adapted| Add {
        def,
        form: 0,
        caller: None,
        file,
        adapted,
    };
    let case = |homes: &[usize], ops: &[Op], add: Add| Case {
        lang: Python,
        files: 4,
        qualified: false,
        mentioned: false,
        homes: homes.to_vec(),
        ops: ops.to_vec(),
        restored: vec![None; ops.len()],
        callers: vec![],
        adds: vec![add],
        remover: MergeSide::Theirs,
    };
    // `Fetch` is all of `users`, and moves to the new file `prices`.
    let module = |qualified, adapted| Case {
        qualified,
        ..case(&[2], &[Op::Move(1)], add(0, 3, adapted))
    };
    let caller = Caller {
        id: 0,
        file: 2,
        uses: vec![Use {
            def: 0,
            renamed: false,
            home: 2,
            form: 0,
        }],
    };
    /// What it is, the case, and the (path, symbol) of each finding.
    type Row = (&'static str, Case, &'static [(&'static str, &'static str)]);
    let table: [Row; 8] = [
        (
            "a name moved to a file that was there",
            case(
                &[0, 0, 2],
                &[Op::Rename, Op::Rename, Op::Move(0)],
                add(2, 0, false),
            ),
            &[("pkg/orders.py", "Total")],
        ),
        (
            "a name from a moved module",
            module(false, false),
            &[("pkg/report.py", "users")],
        ),
        (
            "a moved module",
            module(true, false),
            &[("pkg/report.py", "users")],
        ),
        ("a moved module, adapted", module(true, true), &[]),
        (
            "a name its old home imports back",
            Case {
                callers: vec![caller],
                ..module(false, false)
            },
            &[],
        ),
        (
            "a name whose old home stays without it",
            case(&[2, 2], &[Op::Move(1), Op::Leave], add(0, 3, false)),
            &[("pkg/report.py", "Fetch")],
        ),
        (
            "a read of a name that left the module",
            Case {
                qualified: true,
                ..case(&[2, 2], &[Op::Move(1), Op::Leave], add(0, 3, false))
            },
            &[("pkg/report.py", "Fetch")],
        ),
        (
            "a read of a name that left the module, adapted",
            Case {
                qualified: true,
                ..case(&[2, 2], &[Op::Move(1), Op::Leave], add(0, 3, true))
            },
            &[],
        ),
    ];
    for (what, case, want) in table {
        let want: Broken = want
            .iter()
            .map(|(path, symbol)| (path.to_string(), symbol.to_string(), Some(case.remover)))
            .collect();
        let merge = case.render();
        assert_eq!(merge.broken(), want, "{what}\n{}", merge.show());
        assert_eq!(case.expected(), want, "the model: {what}");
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
    // Cases per language, and whether uses are qualified, with a finding.
    let mut broken: BTreeMap<(Lang, bool), usize> = BTreeMap::new();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let found = c.render().broken();
        let mut count = |what, yes: bool| *seen.entry(what).or_default() += usize::from(yes);
        count("clean", found.is_empty());
        count("several files", found.iter().map(|b| &b.0).collect::<BTreeSet<_>>().len() > 1);
        for (what, side) in [("ours", MergeSide::Ours), ("theirs", MergeSide::Theirs)] {
            count(what, found.iter().any(|b| b.2 == Some(side)));
        }
        let reported = |def: usize| found.iter().any(|b| b.1 == NAMES[def].0);
        let added = |def: usize| c.adds.iter().any(|a| a.def == def && !a.adapted);
        let any = |yes: &dyn Fn(usize) -> bool| (0..c.ops.len()).any(yes);
        count("renamed", any(&|d| c.ops[d] == Op::Rename && reported(d)));
        count("deleted", any(&|d| c.ops[d] == Op::Delete && reported(d)));
        count("moved", any(&|d| matches!(c.ops[d], Op::Move(_)) && added(d)));
        count("moved import", !c.stale_imports(&c.merged()).is_empty() && !found.is_empty());
        count("restored", any(&|d| c.restored[d].is_some() && added(d)));
        count("adapted", c.adds.iter().any(|a| a.adapted && c.removed(a.def)));
        let mut place = |what, yes: &dyn Fn(&Add, usize) -> bool| {
            count(what, c.adds.iter().any(|a| {
                let file = a.caller.map_or(a.file, |at| c.callers[at].file);
                !a.adapted && reported(a.def) && yes(a, file)
            }));
        };
        place("in the file of the definition", &|a, f| f == c.homes[a.def]);
        place("in another file", &|a, f| f != c.homes[a.def]);
        place("in an old caller", &|a, _| a.caller.is_some());
        if !found.is_empty() {
            *broken.entry((c.lang, c.qualified)).or_default() += 1;
        }
    }
    eprintln!("of {CASES}: broken {broken:?}, {seen:?}");
    assert!(broken.len() == 6 && broken.values().all(|n| *n >= 20), "{broken:?}");
    assert!(seen.values().all(|n| *n >= 20), "{seen:?}");
}
