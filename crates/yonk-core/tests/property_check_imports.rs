//! Check removed imports (`checks/imports.rs`) against a model of what each
//! file still binds: one side removes an import, the other adds code that
//! names it. The model writes the merged text itself; the merge engine is not
//! involved. It knows names, not types: a use is broken when nothing in the
//! merged file binds its name.
//!
//! In Python, TypeScript and Go the check counts identifiers and does not
//! resolve scopes, so it is wrong on a few shapes. [`Slot::restrict`] keeps
//! exactly those out of the generated cases.
use std::collections::BTreeSet;

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::{
    checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide},
    Language,
};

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

const NAMES: [&str; 6] = ["codec", "clock", "store", "audit", "router", "cache"];

/// How code can name an import. In the templates `@N` is the name and `@F` a
/// fresh name for the definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Shape {
    /// A use only a file-level binding can satisfy.
    Free,
    /// In a string or comment.
    Inert,
    /// A parameter or local of the same name, and uses of that.
    Scoped,
    /// A member, key or keyword argument of something else.
    Member,
    /// A method, a field or a function's own import: the check takes the name
    /// as bound in the whole file.
    Inner,
}
use Shape::*;

const SHAPES: [Shape; 5] = [Free, Inert, Scoped, Member, Inner];

struct Templates {
    lang: Language,
    paths: [&'static str; 2],
    header: &'static str,
    /// Each import, and what is left of it when only the name is removed.
    imports: &'static [(&'static str, &'static str)],
    /// Imports of the same name from another module.
    reimports: &'static [&'static str],
    /// By [`Shape`].
    shapes: [&'static [&'static str]; 5],
    /// File-level definitions. The first `entities` are entities to Yonk.
    defs: &'static [&'static str],
    entities: usize,
}

static LANGS: [Templates; 3] = [
    Templates {
        lang: Language::Python,
        paths: ["app/main.py", "app/extra.py"],
        header: "import os\n",
        imports: &[
            ("import @N\n", ""),
            ("import lib.@N as @N\n", ""),
            ("import @N.sub\n", ""),
            ("from lib import @N\n", ""),
            ("from lib import other as @N\n", ""),
            ("from lib import pad, @N\n", "from lib import pad\n"),
            (
                "from lib import (\n    pad,\n    other as @N,\n)\n",
                "from lib import (\n    pad,\n)\n",
            ),
        ],
        reimports: &["import new.@N as @N\n", "from new import @N\n"],
        shapes: [
            &[
                "def @F():\n    return @N.run()\n",
                "def @F(v):\n    return @N(v)\n",
                "def @F(v: @N.T) -> None:\n    return None\n",
                "@@N.wrap\ndef @F():\n    return 1\n",
                "def @F(v=@N):\n    return v\n",
                "class @F(@N.Base):\n    pass\n",
                "@F = @N.make()\n",
                "@F = lambda: @N\n",
                "def @F():\n    return [@N for _ in range(3)]\n",
                "def @F():\n    return f\"{@N}\"\n",
                "def @F():\n    return run(@N=@N)\n",
                "def @F():\n    def inner(@N):\n        return @N\n\n    return inner(@N)\n",
                "def @F():\n    try:\n        run()\n    except @N.Error:\n        pass\n",
            ],
            &[
                "def @F():\n    return '@N'\n",
                "# @N.run()\ndef @F():\n    return 1\n",
                "def @F():\n    \"\"\"Call @N.run().\"\"\"\n",
                "def @F(v):\n    return f\"@N {v}\"\n",
            ],
            &[
                "def @F(@N):\n    return @N.run()\n",
                "def @F(@N=1):\n    return @N\n",
                "def @F(*@N):\n    return @N\n",
                "@F = lambda @N: @N\n",
                "def @F():\n    @N = 1\n    return @N\n",
                "def @F():\n    return [@N for @N in range(3)]\n",
                "def @F(v):\n    with v as @N:\n        return @N\n",
            ],
            &[
                "def @F(v):\n    return v.@N\n",
                "def @F(v):\n    return v(@N=1)\n",
            ],
            &[
                "class @F:\n    def @N(self):\n        return self.@N()\n",
                "class @F:\n    @N = 1\n",
                "def @F():\n    import @N\n\n    return @N\n",
            ],
        ],
        defs: &[
            "def @N():\n    return 1\n",
            "class @N:\n    pass\n",
            "@N = 1\n",
            "@N: int = 1\n",
            "async def @N():\n    return 1\n",
            "if os:\n    def @N():\n        return 1\n",
            "try:\n    @N = 1\nexcept OSError:\n    @N = None\n",
            "@N, @F = 1, 2\n",
        ],
        entities: 6,
    },
    Templates {
        lang: Language::TypeScript,
        paths: ["src/main.ts", "src/extra.ts"],
        header: "import os from './os';\n",
        imports: &[
            ("import @N from './lib';\n", ""),
            ("import * as @N from './lib';\n", ""),
            ("import { @N } from './lib';\n", ""),
            ("import { other as @N } from './lib';\n", ""),
            ("import { type @N } from './lib';\n", ""),
            ("import type { @N } from './lib';\n", ""),
            ("import @N = require('./lib');\n", ""),
            (
                "import pad, { @N } from './lib';\n",
                "import pad from './lib';\n",
            ),
            (
                "import { pad, @N } from './lib';\n",
                "import { pad } from './lib';\n",
            ),
        ],
        reimports: &[
            "import @N from './new';\n",
            "import { next as @N } from './new';\n",
        ],
        shapes: [
            &[
                "export function @F() {\n  return @N.run();\n}\n",
                "export function @F(v: number) {\n  return @N(v);\n}\n",
                "export function @F(v: @N) {\n  return v;\n}\n",
                "export function @F(v: @N.T) {\n  return v;\n}\n",
                "export function @F(v: Array<@N>) {\n  return v;\n}\n",
                "export type @F = typeof @N;\n",
                "export function @F() {\n  return { @N };\n}\n",
                "export function @F() {\n  return { k: @N };\n}\n",
                "export const @F = new @N();\n",
                "export const @F = () => @N;\n",
                "export const @F = `${@N}`;\n",
                "export class @F extends @N {}\n",
                "export class @F implements @N {}\n",
                "export { @N as @F };\n",
                "export function @F() {\n  const g = (@N: number) => @N;\n  return g(@N);\n}\n",
            ],
            &[
                "export const @F = '@N';\n",
                "export const @F = `@N`;\n",
                "export const @F = /@N/;\n",
                "// @N.run()\nexport const @F = 1;\n",
                "/** {@link @N} */\nexport const @F = 1;\n",
            ],
            &[
                "export function @F(@N: number) {\n  return @N;\n}\n",
                "export const @F = (@N: number) => @N;\n",
                "export function @F() {\n  const @N = 1;\n  return @N;\n}\n",
                "export function @F({ @N }: P) {\n  return @N;\n}\n",
                "export function @F<@N>(v: @N) {\n  return v;\n}\n",
                "export function @F() {\n  try {\n    run();\n  } catch (@N) {\n    return @N;\n  }\n}\n",
            ],
            &[
                "export function @F(v: P) {\n  return v.@N;\n}\n",
                "export const @F = { @N: 1 };\n",
            ],
            &[
                "export class @F {\n  @N() {\n    return this.@N();\n  }\n}\n",
                "export interface @F {\n  @N: number;\n}\n",
            ],
        ],
        defs: &[
            "export function @N() {\n  return 1;\n}\n",
            "export class @N {}\n",
            "const @N = 1;\n",
            "export let @N = 1;\n",
            "export const @N = () => 1;\n",
            "export enum @N {\n  A,\n}\n",
            "const { @N } = os;\n",
            "const @F = 1, @N = 2;\n",
        ],
        entities: 6,
    },
    Templates {
        lang: Language::Go,
        paths: ["p/main.go", "p/extra.go"],
        header: "package p\n\nimport \"os\"\n",
        imports: &[
            ("import \"example.com/@N\"\n", ""),
            ("import @N \"example.com/lib\"\n", ""),
            ("import \"example.com/@N.v3\"\n", ""),
            ("import \"example.com/@N/v2\"\n", ""),
            (
                "import (\n\t\"example.com/pad\"\n\t\"example.com/@N\"\n)\n",
                "import (\n\t\"example.com/pad\"\n)\n",
            ),
            (
                "import (\n\t@N \"example.com/lib\"\n\t\"example.com/pad\"\n)\n",
                "import (\n\t\"example.com/pad\"\n)\n",
            ),
        ],
        reimports: &["import \"new.io/@N\"\n", "import @N \"new.io/lib\"\n"],
        shapes: [
            &[
                "func @F() int {\n\treturn @N.Run()\n}\n",
                "func @F() any {\n\treturn @N.Run\n}\n",
                "func @F(v @N.T) {}\n",
                "func @F(v []@N.T) {}\n",
                "func @F() *@N.T {\n\treturn nil\n}\n",
                "func @F() any {\n\treturn @N.T{}\n}\n",
                "func @F() any {\n\treturn T{V: @N.V}\n}\n",
                "func @F(v any) any {\n\treturn v.(@N.T)\n}\n",
                "var @F = @N.New()\n",
                "var @F map[string]@N.T\n",
                "type @F struct {\n\tv @N.T\n}\n",
                "type @F struct {\n\t@N.T\n}\n",
                "func @F() int {\n\t@N := @N.New()\n\treturn @N.Size\n}\n",
            ],
            &[
                "const @F = \"@N\"\n",
                "const @F = `@N`\n",
                "// @N.Run\nfunc @F() {}\n",
                "/* @N.Run */\nfunc @F() {}\n",
            ],
            &[
                "func @F(@N int) int {\n\treturn @N\n}\n",
                "func @F(@N T) int {\n\treturn @N.Run()\n}\n",
                "func @F() int {\n\t@N := 1\n\treturn @N\n}\n",
                "func @F() int {\n\tvar @N int\n\treturn @N\n}\n",
                "func @F(v []int) {\n\tfor _, @N := range v {\n\t\trun(@N)\n\t}\n}\n",
                "func (@N T) @F() int {\n\treturn @N.Size\n}\n",
            ],
            &[
                "func @F(v T) int {\n\treturn v.@N\n}\n",
                "func @F() T {\n\treturn T{@N: 1}\n}\n",
            ],
            &[
                "func (t @F) @N() {}\n",
                "type @F struct {\n\t@N int\n}\n",
            ],
        ],
        defs: &[
            "func @N() int {\n\treturn 1\n}\n",
            "type @N struct{}\n",
            "var @N = 1\n",
            "const @N = 1\n",
            "var (\n\t@F = 1\n\t@N = 2\n)\n",
            "type (\n\t@F int\n\t@N int\n)\n",
            "var @F, @N = 1, 2\n",
        ],
        entities: 6,
    },
];

/// What binds a removed name after all. Meaningless for a kept import.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rest {
    Nothing,
    /// The removing side replaced the import with a definition.
    DefinedByRemover,
    DefinedByOther,
    /// The other side imports the name from another module.
    Reimported,
    /// Something outside the file: the removing side still uses the name.
    Ambient,
}
use Rest::*;

const RESTS: [Rest; 5] = [
    Nothing,
    DefinedByRemover,
    DefinedByOther,
    Reimported,
    Ambient,
];

/// A shape and an index into its templates (taken modulo their number).
type Piece = (Shape, usize);

/// One import of a file, and all the code that names it.
#[derive(Clone, Debug)]
struct Slot {
    name: usize,
    import: usize,
    /// The side that removes the import; the other one adds `added`.
    remover: MergeSide,
    removed: bool,
    rest: Rest,
    /// Which definition or new import `rest` is.
    rest_form: usize,
    /// Python: the other side keeps the import beside what `rest` adds.
    beside: bool,
    /// A use in base (a [`Free`] template), which goes with the import.
    base_use: Option<usize>,
    /// Code that is in the removing side and the merge, and in base and the
    /// other side too unless `held_new`.
    held: Option<Piece>,
    held_new: bool,
    added: Vec<Piece>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Side(MergeSide),
    Merged,
}
use Version::*;

fn pick<T>(items: &[T], i: usize) -> &T {
    &items[i % items.len()]
}

impl Slot {
    fn adds(&self, shape: Shape) -> bool {
        self.added.iter().any(|(s, _)| *s == shape)
    }

    fn holds(&self, shape: Shape) -> bool {
        self.held.is_some_and(|(s, _)| s == shape)
    }

    /// The model: whether a new use has nothing left to bind it. Parameters,
    /// locals, members and methods never bind a [`Free`] use.
    fn broken(&self) -> bool {
        self.removed && self.rest == Nothing && self.adds(Free)
    }

    /// Whether the merge has new code that names a removed import, and yet
    /// every use is bound.
    fn near_miss(&self) -> bool {
        let named = !self.added.is_empty() || matches!(self.rest, DefinedByOther | Reimported);
        self.removed && !self.broken() && named
    }

    /// Leave out the shapes the check is known to get wrong, and only those:
    /// the same code is generated wherever the check is right about it. One
    /// more is never generated at all: the other side deletes a member of that
    /// name (`v.codec`), which offsets a new use in the count (a miss).
    fn restrict(&mut self, t: &Templates) {
        self.beside &= t.lang == Language::Python;
        if self.rest == DefinedByOther && self.rest_form % t.defs.len() >= t.entities {
            // False alarm: a module-level name that is no entity (`x, y = 1, 2`,
            // `try: x = 1`) added beside the import.
            self.beside = false;
        }
        if self.rest == Ambient {
            // Not ambient unless the removing side uses it.
            self.base_use = self.base_use.or(Some(self.rest_form));
        }
        if !self.removed || self.rest != Nothing {
            return;
        }
        if self.holds(Scoped) || self.holds(Inner) || self.adds(Inner) {
            // Misses: a local of that name on the removing side counts as proof
            // that the name is ambient; a method, a field or a function's own
            // import counts as a binding of the whole file.
            for (shape, _) in self.added.iter_mut().filter(|(s, _)| *s == Free) {
                *shape = Scoped;
            }
        } else if !self.adds(Free) {
            // False alarms: a new parameter, local or member counts as a use.
            for (shape, _) in &mut self.added {
                if matches!(shape, Scoped | Member) {
                    *shape = Inert;
                }
            }
        }
    }

    /// The slot's imports in `version`, and its other code.
    fn render(&self, t: &Templates, id: usize, version: Version) -> (String, String) {
        let name = NAMES[self.name];
        let fill = |template: &str, f: &str| template.replace("@N", name).replace("@F", f);
        // Which side's edits `version` has.
        let other = matches!(version, Merged) || version == Side(flip(self.remover));
        let gone = self.removed && matches!(version, Side(s) if s == self.remover);
        let gone = gone || (self.removed && version == Merged);
        let rest = if self.removed { self.rest } else { Nothing };
        let replaced = other && matches!(rest, DefinedByOther | Reimported);

        let (whole, left) = pick(t.imports, self.import);
        let mut imports = String::new();
        if gone || (replaced && !self.beside) {
            imports += left;
        } else {
            imports += &fill(whole, "");
        }
        if replaced && rest == Reimported {
            imports += &fill(pick(t.reimports, self.rest_form), "");
        }

        let mut code = Vec::new();
        if (rest == DefinedByRemover && gone) || (rest == DefinedByOther && other) {
            code.push(fill(pick(t.defs, self.rest_form), &format!("def{id}")));
        }
        let mut piece = |(shape, form): Piece, f: String| {
            let templates = t.shapes[shape as usize];
            code.push(fill(pick(templates, form), &f));
        };
        if let Some(form) = self.base_use {
            if !(gone && rest == Nothing) {
                piece((Free, form), format!("old{id}"));
            }
        }
        if let Some(held) = self.held {
            if gone || !self.held_new || version == Merged {
                piece(held, format!("held{id}"));
            }
        }
        if other {
            for (i, added) in self.added.iter().enumerate() {
                piece(*added, format!("new{id}_{i}"));
            }
        }
        (imports, code.join("\n"))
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
    lang: usize,
    files: Vec<Vec<Slot>>,
}

/// A file's path and its base, ours, theirs and merged text.
type Texts = (&'static str, [String; 4]);

impl Case {
    fn templates(&self) -> &'static Templates {
        &LANGS[self.lang]
    }

    fn slots(&self) -> impl Iterator<Item = &Slot> {
        self.files.iter().flatten()
    }

    fn texts(&self) -> Vec<Texts> {
        let t = self.templates();
        let render = |file: usize, slots: &[Slot], version| {
            let (mut imports, mut code) = (t.header.to_string(), String::new());
            for (i, slot) in slots.iter().enumerate() {
                let (a, b) = slot.render(t, file * 10 + i, version);
                imports += &a;
                if !b.is_empty() {
                    code = code + "\n" + &b;
                }
            }
            imports + &code
        };
        let versions = [
            Base,
            Side(MergeSide::Ours),
            Side(MergeSide::Theirs),
            Merged,
        ];
        self.files
            .iter()
            .enumerate()
            .map(|(i, slots)| (t.paths[i], versions.map(|v| render(i, slots, v))))
            .collect()
    }

    /// The path, name and removing side of every finding there must be.
    fn expected(&self) -> Vec<Reported> {
        let mut out = Vec::new();
        for (path, slots) in self.templates().paths.iter().zip(&self.files) {
            for s in slots.iter().filter(|s| s.broken()) {
                out.push((path.to_string(), NAMES[s.name].to_string(), s.remover));
            }
        }
        out.sort();
        out
    }
}

type Reported = (String, String, MergeSide);

fn slots() -> impl Strategy<Value = Slot> {
    let piece = || {
        (
            prop_oneof![
                4 => Just(Free),
                2 => Just(Inert),
                2 => Just(Scoped),
                1 => Just(Member),
                1 => Just(Inner),
            ],
            any::<u16>().prop_map(usize::from),
        )
    };
    let form = || any::<u16>().prop_map(usize::from);
    (
        (form(), any::<bool>(), prop::bool::weighted(0.75)),
        prop_oneof![
            5 => Just(Nothing),
            1 => Just(DefinedByRemover),
            1 => Just(DefinedByOther),
            1 => Just(Reimported),
            1 => Just(Ambient),
        ],
        (form(), any::<bool>()),
        prop::option::of(form()),
        (prop::option::weighted(0.4, piece()), any::<bool>()),
        prop::collection::vec(piece(), 0..4),
    )
        .prop_map(
            |(
                (import, ours, removed),
                rest,
                (rest_form, beside),
                base_use,
                (held, held_new),
                added,
            )| Slot {
                name: 0, // Set by `cases`.
                import,
                remover: if ours {
                    MergeSide::Ours
                } else {
                    MergeSide::Theirs
                },
                removed,
                rest,
                rest_form,
                beside,
                base_use,
                // `Ambient` is the held free use.
                held: held.filter(|(s, _)| *s != Free),
                held_new,
                added,
            },
        )
}

fn cases() -> impl Strategy<Value = Case> {
    let names = || Just((0..NAMES.len()).collect::<Vec<_>>()).prop_shuffle();
    let file = (names(), prop::collection::vec(slots(), 1..4));
    (0..LANGS.len(), prop::collection::vec(file, 1..3)).prop_map(|(lang, files)| Case {
        lang,
        files: files
            .into_iter()
            .map(|(names, mut slots)| {
                for (slot, name) in slots.iter_mut().zip(names) {
                    slot.name = name;
                    slot.restrict(&LANGS[lang]);
                }
                slots
            })
            .collect(),
    })
}

/// This check's findings: other checks share its kind.
fn only_imports(mut found: Vec<Finding>) -> Vec<Finding> {
    found.retain(|f| {
        f.kind == FindingKind::BrokenReference && f.message.contains("removed the import of")
    });
    found
}

/// Check `files` with the versions at `order` as base, ours, theirs, merged.
fn run(files: &[Texts], order: [usize; 4]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, texts)| {
            let [base, ours, theirs, merged] = order.map(|v| texts[v].as_str());
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    only_imports(check_merge(&versions))
}

const AS_WRITTEN: [usize; 4] = [0, 1, 2, 3];
const SWAPPED: [usize; 4] = [0, 2, 1, 3];

fn reported(found: &[Finding]) -> Vec<Reported> {
    let mut out: Vec<_> = found
        .iter()
        .map(|f| {
            let path = f.path.clone().expect("check_merge sets the path");
            (path, f.symbol.clone(), f.side.expect("a side removed it"))
        })
        .collect();
    out.sort();
    out
}

fn context(files: &[Texts], found: &[Finding]) -> String {
    let mut ctx = format!("{found:#?}\n");
    for (path, versions) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            ctx += &format!("--- {path} {label}\n{text}");
        }
    }
    ctx
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn only_uses_nothing_binds_are_reported(c in cases()) {
        let files = c.texts();
        let found = run(&files, AS_WRITTEN);
        prop_assert_eq!(reported(&found), c.expected(), "{}", context(&files, &found));

        // `check` sees one file, and finds the same there.
        for (path, [base, ours, theirs, merged]) in &files {
            let mut alone = only_imports(check(c.templates().lang, base, ours, theirs, merged));
            for f in &mut alone {
                f.path = Some(path.to_string());
            }
            let here: Vec<Finding> =
                found.iter().filter(|f| f.path.as_deref() == Some(*path)).cloned().collect();
            prop_assert_eq!(alone, here, "{}", context(&files, &found));
        }
    }

    #[test]
    fn swapping_the_sides_changes_only_their_names(c in cases()) {
        let files = c.texts();
        let found = run(&files, AS_WRITTEN);
        let mut swapped = run(&files, SWAPPED);
        for f in &mut swapped {
            f.side = f.side.map(flip);
            f.message = f
                .message
                .replace("ours", "\0")
                .replace("theirs", "ours")
                .replace('\0', "theirs");
        }
        swapped.sort();
        prop_assert_eq!(&swapped, &found, "{}", context(&files, &found));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        let files = c.texts();
        for side in [1, 2] {
            for order in [[0, side, 0, side], [0, 0, side, side]] {
                let found = run(&files, order);
                prop_assert!(found.is_empty(), "{:?}\n{}", order, context(&files, &found));
            }
        }
    }
}

/// A template with a syntax error would test the parser's recovery instead.
#[test]
fn every_template_parses() {
    for t in &LANGS {
        let mut parser = tree_sitter::Parser::new();
        let grammar = match t.lang {
            Language::Python => tree_sitter_python::LANGUAGE,
            Language::Go => tree_sitter_go::LANGUAGE,
            _ => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
        };
        parser.set_language(&grammar.into()).unwrap();
        let imports = t.imports.iter().flat_map(|(whole, left)| [*whole, *left]);
        let code = t.shapes.iter().copied().flatten().chain(t.defs).copied();
        for template in imports.chain(t.reimports.iter().copied()).chain(code) {
            let text = template.replace("@N", "codec").replace("@F", "f");
            let src = format!("{}{text}", t.header);
            let tree = parser.parse(&src, None).unwrap();
            assert!(!tree.root_node().has_error(), "{src}");
        }
    }
}

#[test]
fn generator_reaches_the_check() {
    const CASES: usize = 4096;
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    // Cases per language: Python, TypeScript, Go.
    let mut broken = [0; 3];
    let mut near = [0; 3];
    let mut in_both_files = [0; 3];
    // Broken slots with one free use and otherwise only strings and comments,
    // by its template: the finding can only come from that use.
    let mut lone_uses: [BTreeSet<usize>; 3] = Default::default();
    let mut lost_imports: [BTreeSet<usize>; 3] = Default::default();
    // Near-miss slots per language, by what the other side added and by what
    // binds the name.
    let mut near_shapes = [[0; SHAPES.len()]; 3];
    let mut near_rests = [[0; RESTS.len()]; 3];
    // Free uses beside a local or member of the same name.
    let mut mixed = [0; 3];
    for _ in 0..CASES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let (l, t) = (c.lang, c.templates());
        let any_broken = c.slots().any(Slot::broken);
        broken[l] += usize::from(any_broken);
        near[l] += usize::from(!any_broken && c.slots().any(Slot::near_miss));
        in_both_files[l] +=
            usize::from(c.files.len() == 2 && c.files.iter().all(|f| f.iter().any(Slot::broken)));
        for s in c.slots().filter(|s| s.broken()) {
            lost_imports[l].insert(s.import % t.imports.len());
            mixed[l] += usize::from(s.adds(Scoped) || s.adds(Member));
            let mut named = s.added.iter().filter(|(shape, _)| *shape != Inert);
            if let (Some((Free, form)), None) = (named.next(), named.next()) {
                lone_uses[l].insert(form % t.shapes[Free as usize].len());
            }
        }
        for s in c.slots().filter(|s| s.near_miss()) {
            near_rests[l][s.rest as usize] += 1;
            for shape in SHAPES {
                near_shapes[l][shape as usize] += usize::from(s.adds(shape));
            }
        }
    }
    eprintln!(
        "broken {broken:?}, near misses {near:?}, broken in both files {in_both_files:?}, \
         mixed {mixed:?}, near misses by shape {near_shapes:?}, by rest {near_rests:?}, \
         lone uses {lone_uses:?}, lost imports {lost_imports:?}"
    );
    assert!(broken.iter().sum::<usize>() >= CASES / 10);
    assert!(near.iter().sum::<usize>() >= CASES / 10);
    for (l, t) in LANGS.iter().enumerate() {
        assert!(broken[l] >= 30 && near[l] >= 30, "{}", t.lang);
        assert!(in_both_files[l] >= 5 && mixed[l] >= 10, "{}", t.lang);
        assert!(near_shapes[l].iter().all(|n| *n >= 10), "{}", t.lang);
        assert!(near_rests[l].iter().all(|n| *n >= 10), "{}", t.lang);
        assert_eq!(lone_uses[l].len(), t.shapes[Free as usize].len());
        assert_eq!(lost_imports[l].len(), t.imports.len());
    }
}
