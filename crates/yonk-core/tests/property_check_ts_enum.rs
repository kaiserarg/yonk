//! Check removed TypeScript enum members (`broken_enum_members` in
//! `checks/mod.rs`) against a small model: one side removes, renames or moves
//! a member of `E`, the other adds uses of it and code that only looks like
//! one. The model writes the merged text itself, so the merge engine plays no
//! part.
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

const NAMES: [&str; 8] = ["B", "Red", "Blue", "Open", "Done", "B2", "max", "None"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Values {
    /// `B,`: the parser keeps such an enum whole.
    Implicit,
    Number,
    Text,
    Mixed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Remove,
    Rename,
    /// To another declaration of `E`: the merged enum still has it.
    Move,
}

/// How the use file gets the enums.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Import {
    /// `{ E, F }`
    Named,
    /// `{ E as K, F as G }`
    Alias,
    /// `{ E as K, F as E }`: here `E.B` is a use of `F`.
    Swapped,
    /// `* as m`
    Namespace,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    /// The member the change is about, on `E`.
    Member,
    /// A member of `E` nobody touches, or one the using side adds.
    Live,
    /// The same member on the enum `F`.
    OtherEnum,
    /// The member's name without its enum.
    Bare,
    /// The same member on a local variable or parameter called like the enum.
    Shadow,
}

#[derive(Clone, Copy, Debug)]
struct Use {
    what: What,
    form: usize,
    /// `E.B`, `E['B']` or `E["B"]`.
    access: usize,
    use_file: bool,
    /// `Shadow`: the local has the name the file knows the enum by, not `E`.
    own_name: bool,
}

#[derive(Clone, Copy, Debug)]
struct OtherEnum {
    values: Values,
    own_file: bool,
}

#[derive(Clone, Debug)]
struct Case {
    /// Indexes into `NAMES`: the members of `E`, then the name a rename
    /// gives, then the one the using side adds.
    names: Vec<usize>,
    members: usize,
    /// Which member changes.
    at: usize,
    change: Change,
    /// Members from this one on are in a second declaration of `E`.
    split: Option<usize>,
    values: Values,
    /// Members (by name) declared with quotes.
    quoted: u8,
    is_const: bool,
    other_enum: Option<OtherEnum>,
    /// The using side adds a member too.
    grows: bool,
    changer: MergeSide,
    /// `None`: everything is in one file.
    import: Option<Import>,
    tsx: bool,
    /// The using side creates the use file.
    new_file: bool,
    added: Vec<Use>,
    /// A use in base, and whether the changing side updates it.
    existing: Option<(Use, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Changer,
    Other,
    Merged,
}
use Version::*;

impl Version {
    fn changed(self) -> bool {
        matches!(self, Changer | Merged)
    }

    fn used(self) -> bool {
        matches!(self, Other | Merged)
    }
}

const DECL: usize = 0;
const USE: usize = 1;
const FORMS: usize = 8;

fn enum_text(head: &str, name: &str, members: &[usize], values: Values, quoted: u8) -> String {
    let mut s = format!("{head} {name} {{\n");
    for &m in members {
        let n = NAMES[m];
        s += &if quoted & (1 << m) != 0 {
            format!("  '{n}'")
        } else {
            format!("  {n}")
        };
        s += &match values {
            Values::Number => format!(" = {},\n", m + 1),
            Values::Mixed if m % 2 == 0 => format!(" = {},\n", m + 1),
            Values::Text | Values::Mixed => format!(" = '{}',\n", n.to_lowercase()),
            Values::Implicit => ",\n".into(),
        };
    }
    s + "}\n"
}

/// Code around one use of an enum member.
fn use_text(f: &str, form: usize, is_type: bool, e: &str) -> String {
    match form % FORMS {
        0 => format!("export function {f}() {{\n  return {e};\n}}\n"),
        1 => format!("export const {f} = {e};\n"),
        2 if is_type => format!("export let {f}: {e};\n"),
        3 => format!(
            "export function {f}(v: unknown) {{\n  switch (v) {{\n    case {e}:\n      return 1;\n  }}\n  return 0;\n}}\n"
        ),
        4 => format!("export const {f} = (v = {e}) => v;\n"),
        5 => format!("export const {f} = {{ [{e}]: 1 }};\n"),
        6 => format!("export const {f} = `v ${{{e}}}`;\n"),
        _ => format!("export const {f} = (v: unknown) => v === {e};\n"),
    }
}

impl Case {
    fn member(&self) -> usize {
        self.names[self.at]
    }

    /// The members of each declaration of `E`.
    fn parts(&self, version: Version) -> Vec<Vec<usize>> {
        let all = &self.names[..self.members];
        let mut parts = match self.split {
            Some(n) => vec![all[..n].to_vec(), all[n..].to_vec()],
            None => vec![all.to_vec()],
        };
        if version.changed() {
            let part = usize::from(self.split.is_some_and(|n| self.at >= n));
            let i = parts[part]
                .iter()
                .position(|m| *m == self.member())
                .unwrap();
            match self.change {
                Change::Rename => parts[part][i] = self.names[self.members],
                Change::Remove => {
                    parts[part].remove(i);
                }
                Change::Move => {
                    parts[part].remove(i);
                    if parts.len() == 1 {
                        parts.push(Vec::new());
                    }
                    parts[1 - part].push(self.member());
                }
            }
        }
        if version.used() && self.grows {
            parts[0].push(self.names[self.members + 1]);
        }
        parts
    }

    /// The names of `E` and `F` in one file.
    fn locals(&self, file: usize) -> (&'static str, &'static str) {
        let own_f = self.other_enum.is_some_and(|f| f.own_file);
        match self.import.filter(|_| file == USE) {
            None | Some(Import::Named) => ("E", "F"),
            Some(Import::Alias) => ("K", "G"),
            Some(Import::Swapped) => ("K", "E"),
            Some(Import::Namespace) if own_f => ("m.E", "F"),
            Some(Import::Namespace) => ("m.E", "m.F"),
        }
    }

    fn imports(&self) -> String {
        let f = self.other_enum;
        let (from_f, from_e) = match self.import.unwrap() {
            Import::Named => ("F", "E"),
            Import::Alias => ("F as G", "E as K"),
            Import::Swapped => ("F as E", "E as K"),
            Import::Namespace => ("F", ""),
        };
        let mut s = match (from_e, f) {
            ("", _) => "import * as m from './e';\n".to_string(),
            (e, Some(f)) if !f.own_file => format!("import {{ {e}, {from_f} }} from './e';\n"),
            (e, _) => format!("import {{ {e} }} from './e';\n"),
        };
        if f.is_some_and(|f| f.own_file) {
            s += &format!("import {{ {from_f} }} from './f';\n");
        }
        s
    }

    fn file_of(&self, u: &Use) -> usize {
        if self.import.is_some() && u.use_file {
            USE
        } else {
            DECL
        }
    }

    /// The name of the local variable a `Shadow` makes.
    fn shadow(&self, u: &Use) -> &'static str {
        match self.locals(self.file_of(u)).0 {
            "K" if u.own_name => "K",
            _ => "E",
        }
    }

    /// Without the one shape the check gets wrong: it reports a new `E.B` in
    /// a file that declares or imports `E` even where `E` is a parameter or a
    /// local variable, as `ts_enum_uses` knows no scopes. Smallest case: one
    /// side removes `B` from `enum E { A, B }`, the other adds
    /// `function f(E: { B: number }) { return E.B; }`. Such a local moves to a
    /// file where the enum has another name, or becomes a bare `B`.
    fn without_shadowed_enum(mut self) -> Self {
        for i in 0..self.added.len() {
            let mut u = self.added[i];
            if u.what != What::Shadow {
                continue;
            }
            u.own_name = false;
            if self.locals(self.file_of(&u)).0 == "E" {
                match self.import {
                    None | Some(Import::Named) => u.what = What::Bare,
                    Some(_) => u.use_file = true,
                }
            }
            self.added[i] = u;
        }
        self
    }

    /// `updated`: the changing side's version of a use of the member.
    fn render_use(&self, f: &str, u: &Use, updated: bool) -> String {
        let file = self.file_of(u);
        let (e, other) = self.locals(file);
        let b = NAMES[self.member()];
        let kept = self.names[(self.at + 1) % self.members];
        let on = |object: &str, member: &str| match u.access {
            0 => format!("{object}.{member}"),
            1 => format!("{object}['{member}']"),
            _ => format!("{object}[\"{member}\"]"),
        };
        let on_enum = |object: &str, member| use_text(f, u.form, u.access == 0, &on(object, member));
        match u.what {
            What::Member if updated && self.change == Change::Rename => {
                on_enum(e, NAMES[self.names[self.members]])
            }
            What::Member if updated && self.change == Change::Remove => on_enum(e, NAMES[kept]),
            What::Member => on_enum(e, b),
            What::Live if self.grows && f != "existing" && u.form % 2 == 0 => {
                on_enum(e, NAMES[self.names[self.members + 1]])
            }
            What::Live => on_enum(e, NAMES[kept]),
            What::OtherEnum => on_enum(other, b),
            What::Bare => match u.form % 5 {
                0 => format!("export function {f}({b}: number) {{\n  return {b};\n}}\n"),
                1 => format!("export function {f}() {{\n  const {b} = 1;\n  return {{ {b} }};\n}}\n"),
                2 => format!("export const {f} = {{ {b}: 1 }};\n"),
                3 => format!("// {e}.{b}\nexport const {f} = '{e}.{b}';\n"),
                _ => format!("export const {f} = ({b}: string) => [{b}, {b}];\n"),
            },
            What::Shadow => {
                let e = self.shadow(u);
                let x = on(e, b);
                match u.form % 4 {
                    0 => format!("export function {f}({e}: {{ {b}: number }}) {{\n  return {x};\n}}\n"),
                    1 => format!("export const {f} = ({e}: any) => {x};\n"),
                    2 => format!("export function {f}() {{\n  const {e} = {{ {b}: 1 }};\n  return {x};\n}}\n"),
                    _ => format!("export function {f}() {{\n  let {e} = {{ {b}: 1 }};\n  {{\n    return {x};\n  }}\n}}\n"),
                }
            }
        }
    }

    fn render(&self, version: Version, file: usize) -> String {
        if file == USE && self.new_file && !version.used() {
            return String::new();
        }
        let mut s = String::new();
        if file == DECL {
            let head = if self.is_const {
                "export const enum"
            } else {
                "export enum"
            };
            if let Some(f) = self.other_enum {
                s += &if f.own_file {
                    "import { F } from './f';\n\n".to_string()
                } else {
                    self.other_text(f) + "\n"
                };
            }
            for (i, part) in self.parts(version).iter().enumerate() {
                // Only one declaration may leave out its first value.
                let values = match self.values {
                    Values::Implicit if i > 0 => Values::Number,
                    v => v,
                };
                s += &enum_text(head, "E", part, values, self.quoted);
                s += &format!("\nexport function pad{i}() {{\n  return {i};\n}}\n");
            }
        } else {
            s += &self.imports();
            s += "\nexport const pad = 1;\n";
        }
        if let Some((u, updates)) = self.existing.filter(|(u, _)| self.file_of(u) == file) {
            s += "\n";
            s += &self.render_use("existing", &u, updates && version.changed());
        }
        if version.used() {
            for (i, u) in self.added.iter().enumerate() {
                if self.file_of(u) == file {
                    s += "\n";
                    s += &self.render_use(&format!("use{i}"), u, false);
                }
            }
        }
        s
    }

    fn other_text(&self, f: OtherEnum) -> String {
        let kept = self.names[(self.at + 1) % self.members];
        enum_text("export enum", "F", &[kept, self.member()], f.values, 0)
    }

    /// Each file's path and its text in `versions`: base, ours, theirs, merged.
    fn files_of(&self, versions: [Version; 4]) -> Files {
        let mut out = vec![("src/e.ts", versions.map(|v| self.render(v, DECL)))];
        // Unchanged, but always passed: without it the check reports `F.B` as a
        // use of the `B` that `enum E { A = 1, B = 2 }` lost, as nothing says
        // that the imported `F` is another enum.
        if let Some(f) = self.other_enum.filter(|f| f.own_file) {
            out.push(("src/f.ts", versions.map(|_| self.other_text(f))));
        }
        if self.import.is_some() {
            out.push((self.use_path(), versions.map(|v| self.render(v, USE))));
        }
        out
    }

    fn files(&self) -> Files {
        self.files_of(match self.changer {
            MergeSide::Ours => [Base, Changer, Other, Merged],
            MergeSide::Theirs => [Base, Other, Changer, Merged],
        })
    }

    fn use_path(&self) -> &'static str {
        if self.tsx {
            "src/use.tsx"
        } else {
            "src/use.ts"
        }
    }

    /// The model: how many added uses in each file name a member of `E` that
    /// the merged enum lacks.
    fn broken(&self) -> [usize; 2] {
        let mut n = [0; 2];
        let has = self.parts(Merged).concat().contains(&self.member());
        for u in &self.added {
            if u.what == What::Member && !has {
                n[self.file_of(u)] += 1;
            }
        }
        n
    }

    /// What a check that only looks at names would wrongly report, for a case
    /// that is not broken.
    fn near_misses(&self) -> Vec<Near> {
        if self.broken() != [0; 2] {
            return Vec::new();
        }
        self.added
            .iter()
            .filter_map(|u| match u.what {
                What::Member => Some(Near::Moved),
                What::OtherEnum => Some(Near::OtherEnum),
                What::Bare => Some(Near::Bare),
                What::Shadow => Some(Near::Shadow),
                What::Live => None,
            })
            // Without the member gone, nothing else is close to a finding.
            .filter(|n| *n == Near::Moved || self.change != Change::Move)
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Near {
    Moved,
    OtherEnum,
    Bare,
    Shadow,
}

type Files = Vec<(&'static str, [String; 4])>;

fn uses() -> impl Strategy<Value = Use> {
    (
        prop_oneof![
            2 => Just(What::Member),
            1 => Just(What::Live),
            2 => Just(What::OtherEnum),
            2 => Just(What::Bare),
            2 => Just(What::Shadow),
        ],
        0..FORMS * 5,
        0usize..3,
        prop::bool::weighted(0.7),
        any::<bool>(),
    )
        .prop_map(|(what, form, access, use_file, own_name)| Use {
            what,
            form,
            access,
            use_file,
            own_name,
        })
}

fn values() -> impl Strategy<Value = Values> {
    prop::sample::select(vec![
        Values::Implicit,
        Values::Number,
        Values::Text,
        Values::Mixed,
    ])
}

fn cases() -> impl Strategy<Value = Case> {
    let names: Vec<usize> = (0..NAMES.len()).collect();
    let import = prop::sample::select(vec![
        Import::Named,
        Import::Alias,
        Import::Swapped,
        Import::Namespace,
    ]);
    (
        (Just(names).prop_shuffle(), 2usize..6, 0usize..60),
        prop_oneof![
            3 => Just(Change::Remove),
            2 => Just(Change::Rename),
            1 => Just(Change::Move),
        ],
        prop::option::weighted(0.3, 0usize..60),
        (values(), any::<u8>(), any::<u8>(), any::<bool>()),
        prop::option::weighted(0.6, (values(), any::<bool>())),
        (any::<bool>(), any::<bool>()),
        prop::option::weighted(0.7, import),
        (any::<bool>(), prop::bool::weighted(0.3)),
        prop::collection::vec(uses(), 1..4),
        prop::option::of((uses(), any::<bool>())),
    )
        .prop_map(
            |(
                (names, members, at),
                change,
                split,
                (values, quoted, quoted_too, is_const),
                other_enum,
                (grows, ours),
                import,
                (tsx, new_file),
                mut added,
                mut existing,
            )| {
                let other_enum = other_enum.map(|(values, own_file)| OtherEnum {
                    values,
                    own_file: own_file && import.is_some(),
                });
                for u in added.iter_mut().chain(existing.iter_mut().map(|(u, _)| u)) {
                    if u.what == What::OtherEnum && other_enum.is_none() {
                        u.what = What::Bare;
                    }
                }
                if let Some((u, _)) = &mut existing {
                    u.use_file &= !new_file;
                }
                Case {
                    names,
                    members,
                    at: at % members,
                    change,
                    split: split.map(|n| 1 + n % (members - 1)),
                    values,
                    quoted: quoted & quoted_too,
                    is_const,
                    other_enum,
                    grows,
                    changer: if ours {
                        MergeSide::Ours
                    } else {
                        MergeSide::Theirs
                    },
                    import,
                    tsx,
                    new_file,
                    added,
                    existing,
                }
            },
        )
}

/// The cases whose findings the model predicts.
fn judged_cases() -> impl Strategy<Value = Case> {
    cases().prop_map(Case::without_shadowed_enum)
}

/// The broken references in a merge: one file through `check`, several
/// through `check_merge`.
fn broken_references(files: &Files) -> Vec<Finding> {
    let mut found = match &files[..] {
        [(_, [base, ours, theirs, merged])] => {
            check(Language::TypeScript, base, ours, theirs, merged)
        }
        _ => {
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
        }
    };
    found.retain(|f| f.kind == FindingKind::BrokenReference);
    found
}

fn side_name(side: MergeSide) -> &'static str {
    match side {
        MergeSide::Ours => "ours",
        MergeSide::Theirs => "theirs",
    }
}

fn swapped(side: MergeSide) -> MergeSide {
    match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    }
}

fn show(files: &Files, found: &[Finding]) -> String {
    let mut s = format!("{found:#?}\n");
    for (path, versions) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            s += &format!("--- {path} {label}\n{text}");
        }
    }
    s
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn only_new_uses_of_a_lost_member_are_reported(c in judged_cases()) {
        let files = c.files();
        let found = broken_references(&files);
        // One finding per file; its message counts the uses.
        let member = NAMES[c.member()];
        let (by, user) = (side_name(c.changer), side_name(swapped(c.changer)));
        let expected: Vec<Finding> = c
            .broken()
            .into_iter()
            .zip(["src/e.ts", c.use_path()])
            .filter(|(n, _)| *n > 0)
            .map(|(n, path)| Finding {
                path: (files.len() > 1).then(|| path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: member.to_string(),
                side: Some(c.changer),
                message: format!(
                    "`E.{member}` was renamed or deleted by {by}, but {user} added {n} use{} \
                     of it that the merge kept",
                    if n == 1 { "" } else { "s" },
                ),
            })
            .collect();
        prop_assert!(found == expected, "expected {expected:#?}\nfound {}", show(&files, &found));
    }

    #[test]
    fn swapping_the_sides_gives_the_same_findings(c in cases()) {
        let files = c.files();
        let found = broken_references(&files);
        let mut other = c.clone();
        other.changer = swapped(c.changer);
        // The same findings, but for the names of the sides.
        let swap = |mut f: Finding| {
            f.side = f.side.map(swapped);
            f.message = f
                .message
                .replace("ours", "\0")
                .replace("theirs", "ours")
                .replace('\0', "theirs");
            f
        };
        let mut back: Vec<Finding> =
            broken_references(&other.files()).into_iter().map(swap).collect();
        back.sort();
        prop_assert!(found == back, "swapped {back:#?}\nfound {}", show(&files, &found));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(c in cases()) {
        for side in [Changer, Other] {
            for versions in [[Base, side, Base, side], [Base, Base, side, side]] {
                let files = c.files_of(versions);
                let found = broken_references(&files);
                prop_assert!(found.is_empty(), "{versions:?} {}", show(&files, &found));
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
    let strategy = judged_cases();
    const SAMPLE: usize = 1024;
    let (mut broken, mut near) = (0, 0);
    let mut near_kinds = [0; 4];
    // Broken cases by what they show.
    let mut values = [0; 4];
    let mut changes = [0; 2];
    let mut imports = [0; 4];
    let mut access = [0; 3];
    let (mut one_file, mut split, mut other_enum, mut leftover) = (0, 0, 0, 0);
    for _ in 0..SAMPLE {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let misses = c.near_misses();
        near += usize::from(!misses.is_empty());
        for (n, kind) in near_kinds.iter_mut().zip([
            Near::Moved,
            Near::OtherEnum,
            Near::Bare,
            Near::Shadow,
        ]) {
            *n += usize::from(misses.contains(&kind));
        }
        let [_, in_use_file] = c.broken();
        if c.broken() == [0; 2] {
            continue;
        }
        broken += 1;
        values[c.values as usize] += 1;
        changes[c.change as usize] += 1;
        one_file += usize::from(c.import.is_none());
        if let (Some(import), true) = (c.import, in_use_file > 0) {
            imports[import as usize] += 1;
        }
        for (i, n) in access.iter_mut().enumerate() {
            let hit = |u: &Use| u.what == What::Member && u.access == i;
            *n += usize::from(c.added.iter().any(hit));
        }
        split += usize::from(c.split.is_some());
        other_enum += usize::from(c.added.iter().any(|u| u.what == What::OtherEnum));
        // The changing side left a use of its own broken: not the merge's.
        leftover += usize::from(
            c.existing
                .is_some_and(|(u, updates)| u.what == What::Member && !updates),
        );
    }
    eprintln!(
        "broken {broken}, near misses {near} (moved, other enum, bare, shadow: {near_kinds:?}); \
         broken by values {values:?}, change {changes:?}, import {imports:?}, access {access:?}, \
         one file {one_file}, split {split}, with another enum's {other_enum}, leftover {leftover}"
    );
    assert!(broken * 10 >= SAMPLE && near * 10 >= SAMPLE);
    assert!(near_kinds.iter().all(|n| *n >= 10));
    assert!(values.iter().chain(&changes).all(|n| *n >= 10));
    assert!(imports.iter().chain(&access).all(|n| *n >= 10));
    assert!(one_file >= 10 && split >= 10 && other_enum >= 10 && leftover >= 5);
}
