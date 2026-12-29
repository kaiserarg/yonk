//! Check missing struct fields (`checks/fields.rs`) against a model of what
//! each language's compiler accepts: one side adds or removes a field of a
//! type, the other adds literals written for the old fields.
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

const NAMES: [&str; 8] = [
    "id", "name", "size", "kind", "path", "flag", "note", "owner",
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lang {
    Rust,
    Go,
    Interface,
    Alias,
    Class,
}
use Lang::*;

impl Lang {
    fn is_ts(self) -> bool {
        matches!(self, Interface | Alias | Class)
    }

    /// Index for the per-language counts.
    fn family(self) -> usize {
        match self {
            Rust => 0,
            Go => 1,
            Interface | Alias | Class => 2,
        }
    }

    /// The type's file and the use file.
    fn paths(self) -> [&'static str; 2] {
        match self {
            Rust => ["src/model.rs", "src/usage.rs"],
            Go => ["p/types.go", "p/use.go"],
            Interface | Alias | Class => ["src/model.ts", "src/usage.ts"],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Field {
    /// Index into `NAMES`.
    name: usize,
    /// TypeScript: declared with `?`. Rust: an `Option`, which a literal must
    /// still set. Go has no such thing.
    optional: bool,
}

/// How a literal is written, whatever fields it is written for.
#[derive(Clone, Debug)]
struct Style {
    /// Sort key of each name, for shuffled keys.
    order: [u8; 8],
    /// Which names to set, where the language lets a literal omit them.
    mask: u8,
    keyed: bool,
    open: bool,
    /// A literal of the unchanged type `Q`.
    decoy: bool,
    /// The merge resolution rewrote it for the new fields.
    adapted: bool,
    form: usize,
    use_file: bool,
}

#[derive(Clone, Debug)]
enum Values {
    Keys(Vec<Field>),
    /// Go, unkeyed: this many values.
    Count(usize),
}

#[derive(Clone, Debug)]
struct Literal<'a> {
    fn_name: String,
    style: &'a Style,
    values: Values,
}

const TS_FORMS: usize = 9;
const TS_AS: usize = 8;
const GO_FORMS: usize = 12;
/// The first Go form that leaves out the literal's type (`[]P{{1}}`).
const GO_ELIDED: usize = 3;

impl Literal<'_> {
    fn form(&self, lang: Lang) -> usize {
        match lang {
            _ if self.style.decoy && lang != Go => 0,
            Rust => self.style.form % 4,
            Go => self.style.form % GO_FORMS,
            Interface | Alias | Class => self.style.form % TS_FORMS,
        }
    }

    /// Shapes the module doc says the check never judges.
    fn skipped(&self, lang: Lang) -> bool {
        self.style.open || (lang.is_ts() && self.form(lang) == TS_AS)
    }

    fn render(&self, lang: Lang) -> String {
        let f = &self.fn_name;
        let ty = if self.style.decoy { "Q" } else { "P" };
        let form = self.form(lang);
        let mut items: Vec<String> = match &self.values {
            Values::Count(n) => vec!["1".into(); *n],
            Values::Keys(keys) => keys
                .iter()
                .map(|k| {
                    let name = NAMES[k.name];
                    match lang {
                        Rust if form == 3 => name.into(),
                        Rust if k.optional => format!("{name}: None"),
                        _ if lang.is_ts() && form == 7 => format!("'{name}': 1"),
                        _ => format!("{name}: 1"),
                    }
                })
                .collect(),
        };
        match lang {
            Rust => {
                let mut params = Vec::new();
                if self.style.open {
                    items.push("..rest".into());
                    params.push(format!("rest: {ty}"));
                }
                if let (3, Values::Keys(keys)) = (form, &self.values) {
                    params.extend(keys.iter().map(|k| rust_field(*k)));
                }
                let (params, body) = (params.join(", "), items.join(", "));
                match form {
                    1 => format!(
                        "pub fn {f}({params}) -> P {{\n    crate::model::P {{ {body} }}\n}}\n"
                    ),
                    2 => format!(
                        "impl P {{\n    pub fn {f}({params}) -> Self {{\n        Self {{ {body} }}\n    }}\n}}\n"
                    ),
                    _ => format!("pub fn {f}({params}) -> {ty} {{\n    {ty} {{ {body} }}\n}}\n"),
                }
            }
            Go => {
                let body = items.join(", ");
                // The function's result type, and its literal's type and body.
                let (ret, lit_ty, lit) = match form {
                    1 => (format!("*{ty}"), format!("&{ty}"), body),
                    2 => {
                        let lines: String = items.iter().map(|i| format!("\t\t{i},\n")).collect();
                        (ty.into(), ty.into(), format!("\n{lines}\t"))
                    }
                    // `[...]P` is only a type in a literal.
                    5 => (
                        format!("[1]{ty}"),
                        format!("[...]{ty}"),
                        format!("{{{body}}}"),
                    ),
                    _ => {
                        let (t, lit) = match form {
                            3 => (format!("[]{ty}"), format!("{{{body}}}")),
                            4 => (format!("[1]{ty}"), format!("{{{body}}}")),
                            6 => (format!("map[string]{ty}"), format!("\"a\": {{{body}}}")),
                            7 => (format!("map[{ty}]string"), format!("{{{body}}}: \"a\"")),
                            8 => (format!("[][]{ty}"), format!("{{{{{body}}}}}")),
                            9 => (format!("[]*{ty}"), format!("{{{body}}}")),
                            10 => (
                                format!("map[string][]{ty}"),
                                format!("\"a\": {{{{{body}}}}}"),
                            ),
                            11 => (format!("[]{ty}"), format!("0: {{{body}}}")),
                            _ => (ty.into(), body),
                        };
                        (t.clone(), t, lit)
                    }
                };
                format!("func {f}() {ret} {{\n\treturn {lit_ty}{{{lit}}}\n}}\n")
            }
            Interface | Alias | Class => {
                let mut param = String::new();
                if self.style.open {
                    items.insert(0, "...rest".into());
                    param = format!("rest: {ty}");
                }
                let lit = format!("{{ {} }}", items.join(", "));
                let function = |ret: &str, body: String| {
                    format!("export function {f}({param}){ret} {{\n  {body}\n}}\n")
                };
                match form {
                    1 => function("", format!("return {lit} satisfies P;")),
                    2 => function(": P", format!("return {lit};")),
                    3 => format!("export const {f} = ({param}): P => ({lit});\n"),
                    4 => format!(
                        "export async function {f}({param}): Promise<P> {{\n  return {lit};\n}}\n"
                    ),
                    5 => function("", format!("const ps: P[] = [{lit}];\n  return ps;")),
                    6 => function("", format!("take({lit});")),
                    TS_AS => function("", format!("return {lit} as P;")),
                    _ => function("", format!("const p: {ty} = {lit};\n  return p;")),
                }
            }
        }
    }
}

fn rust_field(f: Field) -> String {
    let ty = if f.optional { "Option<i32>" } else { "i32" };
    format!("{}: {ty}", NAMES[f.name])
}

fn render_type(lang: Lang, name: &str, fields: &[Field]) -> String {
    let (head, tail) = match lang {
        Rust => (format!("pub struct {name} {{\n"), "}\n"),
        Go => (format!("type {name} struct {{\n"), "}\n"),
        Interface => (format!("export interface {name} {{\n"), "}\n"),
        Alias => (format!("export type {name} = {{\n"), "};\n"),
        Class => (
            format!("export class {name} {{\n  static count = 0;\n"),
            "  constructor() {}\n}\n",
        ),
    };
    let body: String = fields
        .iter()
        .map(|f| {
            let n = NAMES[f.name];
            match lang {
                Rust => format!("    pub {},\n", rust_field(*f)),
                Go => format!("\t{n} int\n"),
                _ if f.optional => format!("  {n}?: number;\n"),
                Class => format!("  {n}: number = 1;\n"),
                _ => format!("  {n}: number;\n"),
            }
        })
        .collect();
    head + &body + tail
}

/// The model: whether a closed literal compiles against `fields`.
fn compiles(lang: Lang, values: &Values, fields: &[Field]) -> bool {
    let declared = |k: &Field| fields.iter().any(|f| f.name == k.name);
    match (lang, values) {
        // Every field exactly once (E0063, E0560).
        (Rust, Values::Keys(keys)) => keys.len() == fields.len() && keys.iter().all(declared),
        (Go, Values::Keys(keys)) => keys.iter().all(declared),
        (Go, Values::Count(n)) => *n == 0 || *n == fields.len(),
        // No excess property check against an empty type.
        (_, Values::Keys(_)) if fields.is_empty() => true,
        // TS2741 for a missing property, TS2353 for an unknown one.
        (_, Values::Keys(keys)) => {
            let set = |f: &Field| keys.iter().any(|k| k.name == f.name);
            fields.iter().all(|f| f.optional || set(f)) && keys.iter().all(declared)
        }
        (_, Values::Count(_)) => unreachable!("only Go has unkeyed literals"),
    }
}

/// A literal in `style` that compiles against `fields`.
fn write_for(lang: Lang, style: &Style, fields: &[Field]) -> Values {
    if lang == Go && !style.keyed {
        return Values::Count(fields.len());
    }
    let mut keys: Vec<Field> = fields
        .iter()
        .copied()
        .filter(|f| {
            let must = match lang {
                _ if style.open => false,
                Rust => true,
                Go => false,
                Interface | Alias | Class => !f.optional,
            };
            must || style.mask & (1 << f.name) != 0
        })
        .collect();
    keys.sort_by_key(|f| style.order[f.name]);
    Values::Keys(keys)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Changer,
    Other,
    Merged,
}
use Version::*;

#[derive(Clone, Debug)]
struct Case {
    lang: Lang,
    old: Vec<Field>,
    new: Vec<Field>,
    changer: MergeSide,
    two_files: bool,
    /// Literals the other side adds.
    added: Vec<Style>,
    /// A literal in base, which the changing side rewrites.
    existing: Option<Style>,
    /// A literal the changing side adds.
    own: Option<Style>,
}

impl Case {
    fn literals(&self, version: Version) -> Vec<Literal<'_>> {
        let write = |fn_name: String, style, fields: &[Field]| Literal {
            fn_name,
            style,
            values: write_for(self.lang, style, fields),
        };
        let mut out = Vec::new();
        let changed = matches!(version, Changer | Merged);
        if let Some(style) = &self.existing {
            let fields = if changed { &self.new } else { &self.old };
            out.push(write("existing".into(), style, fields));
        }
        if let (Some(style), true) = (&self.own, changed) {
            out.push(write("own".into(), style, &self.new));
        }
        if matches!(version, Other | Merged) {
            for (i, style) in self.added.iter().enumerate() {
                let adapted = version == Merged && style.adapted && !style.decoy;
                let fields = if adapted { &self.new } else { &self.old };
                out.push(write(format!("make{i}"), style, fields));
            }
        }
        out
    }

    fn file_of(&self, l: &Literal) -> usize {
        usize::from(self.two_files && l.style.use_file)
    }

    fn render(&self, version: Version, file: usize) -> String {
        let fields = match version {
            Base | Other => &self.old,
            Changer | Merged => &self.new,
        };
        let mut s = String::new();
        if self.lang == Go {
            s += "package p\n\n";
        }
        if file == 0 {
            s += &render_type(self.lang, "P", fields);
            s.push('\n');
            s += &render_type(self.lang, "Q", &self.old);
            if self.lang.is_ts() {
                s += "\nexport function take(p: P) {\n  return p;\n}\n";
            }
        } else {
            s += match self.lang {
                Rust => "use crate::model::{P, Q};\n",
                Go => "",
                Interface | Alias | Class => "import { P, Q, take } from './model';\n",
            };
        }
        for l in self.literals(version) {
            if self.file_of(&l) == file {
                s.push('\n');
                s += &l.render(self.lang);
            }
        }
        s
    }

    /// Each file's path and its base, ours, theirs and merged text.
    fn files(&self) -> Vec<(&'static str, [String; 4])> {
        let versions = match self.changer {
            MergeSide::Ours => [Base, Changer, Other, Merged],
            MergeSide::Theirs => [Base, Other, Changer, Merged],
        };
        (0..=usize::from(self.two_files))
            .map(|i| (self.lang.paths()[i], versions.map(|v| self.render(v, i))))
            .collect()
    }

    /// How many literals of each merged file no longer compile and must be
    /// reported.
    fn broken(&self) -> [usize; 2] {
        let mut n = [0; 2];
        for l in self.literals(Merged) {
            let fields = if l.style.decoy { &self.old } else { &self.new };
            if !l.skipped(self.lang) && !compiles(self.lang, &l.values, fields) {
                n[self.file_of(&l)] += 1;
            }
        }
        n
    }
}

fn styles() -> impl Strategy<Value = Style> {
    (
        any::<[u8; 8]>(),
        any::<u8>(),
        any::<bool>(),
        prop::bool::weighted(0.2),
        prop::bool::weighted(0.15),
        prop::bool::weighted(0.15),
        0usize..36, // A multiple of every language's form count.
        any::<bool>(),
    )
        .prop_map(
            |(order, mask, keyed, open, decoy, adapted, form, use_file)| Style {
                order,
                mask,
                keyed,
                open,
                decoy,
                adapted,
                form,
                use_file,
            },
        )
}

fn cases() -> impl Strategy<Value = Case> {
    let names: Vec<usize> = (0..NAMES.len()).collect();
    (
        prop_oneof![
            2 => Just(Rust),
            2 => Just(Go),
            1 => Just(Interface),
            1 => Just(Alias),
            1 => Just(Class),
        ],
        Just(names).prop_shuffle(),
        prop::collection::vec(any::<bool>(), 1..6),
        (any::<bool>(), any::<bool>(), 0usize..60),
        any::<bool>(),
        any::<bool>(),
        prop::collection::vec(styles(), 1..6),
        prop::option::of(styles()),
        prop::option::of(styles()),
    )
        .prop_map(
            |(
                lang,
                names,
                optional,
                (add, new_optional, at),
                ours,
                two_files,
                mut added,
                mut existing,
                mut own,
            )| {
                let old: Vec<Field> = optional
                    .iter()
                    .zip(&names)
                    .map(|(&optional, &name)| Field { name, optional })
                    .collect();
                let mut new = old.clone();
                if add {
                    let field = Field {
                        name: names[old.len()],
                        optional: new_optional,
                    };
                    new.insert(at % (old.len() + 1), field);
                } else {
                    new.remove(at % old.len());
                }
                for s in added.iter_mut().chain(&mut existing).chain(&mut own) {
                    s.open &= lang != Go; // Go has no rest syntax.
                }
                for s in existing.iter_mut().chain(&mut own) {
                    s.decoy = false;
                }
                Case {
                    lang,
                    old,
                    new,
                    changer: if ours {
                        MergeSide::Ours
                    } else {
                        MergeSide::Theirs
                    },
                    two_files,
                    added,
                    existing,
                    own,
                }
            },
        )
}

fn missing_fields(files: &[(&'static str, [String; 4])]) -> Vec<Finding> {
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
    found
}

#[derive(Clone, Debug)]
enum Damage {
    Nothing,
    Truncate(usize),
    Insert(usize, String),
    DeleteLine(usize),
    DuplicateLine(usize),
}

fn damages() -> impl Strategy<Value = Damage> {
    let junk = prop::collection::vec(
        prop::sample::select(vec![
            "{", "}", "(", "..", "...", "'", "\"", "`", ",", ":", "é", "\0", "\n",
        ]),
        1..5,
    );
    prop_oneof![
        2 => Just(Damage::Nothing),
        1 => any::<usize>().prop_map(Damage::Truncate),
        1 => (any::<usize>(), junk).prop_map(|(at, j)| Damage::Insert(at, j.concat())),
        2 => any::<usize>().prop_map(Damage::DeleteLine),
        2 => any::<usize>().prop_map(Damage::DuplicateLine),
    ]
}

impl Damage {
    fn apply(&self, s: &mut String) {
        let boundary = |at: usize| {
            let mut at = at % (s.len() + 1);
            while !s.is_char_boundary(at) {
                at -= 1;
            }
            at
        };
        match self {
            Damage::Nothing => {}
            Damage::Truncate(at) => s.truncate(boundary(*at)),
            Damage::Insert(at, junk) => s.insert_str(boundary(*at), junk),
            Damage::DeleteLine(at) | Damage::DuplicateLine(at) => {
                let mut lines: Vec<&str> = s.split_inclusive('\n').collect();
                let at = at % lines.len();
                if matches!(self, Damage::DeleteLine(_)) {
                    lines.remove(at);
                } else {
                    lines.insert(at, lines[at]);
                }
                *s = lines.concat();
            }
        }
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn stale_literals_are_reported_and_valid_ones_never(c in cases()) {
        let files = c.files();
        let mut found = missing_fields(&files);
        found.sort_by(|a, b| a.path.cmp(&b.path));
        let mut ctx = format!("{found:#?}\n");
        for (path, versions) in &files {
            for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
                ctx += &format!("--- {path} {label}\n{text}");
            }
        }
        // One finding per file with a broken literal; the message counts them.
        let expected: Vec<(&str, usize)> = c
            .lang
            .paths()
            .into_iter()
            .zip(c.broken())
            .filter(|(_, n)| *n > 0)
            .collect();
        prop_assert_eq!(found.len(), expected.len(), "expected {:?}\n{}", expected, ctx);
        for (f, (path, n)) in found.iter().zip(&expected) {
            prop_assert!(
                f.path.as_deref() == Some(*path)
                    && f.symbol == "P"
                    && f.side == Some(c.changer)
                    && f.message.contains(&format!("added {n} `P` literal")),
                "expected {expected:?}\n{ctx}"
            );
        }
    }

    #[test]
    fn never_panics_on_damaged_input(
        c in cases(),
        damage in prop::collection::vec(damages(), 8),
    ) {
        let mut files = c.files();
        for (text, d) in files.iter_mut().flat_map(|(_, v)| v).zip(&damage) {
            d.apply(text);
        }
        missing_fields(&files);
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
    // Per language: Rust, Go, TypeScript.
    let mut reported = [0; 3];
    let mut in_use_file = [0; 3];
    let mut valid = [0; 3];
    // Valid though written for the old fields. Impossible in Rust, where any
    // field change breaks every closed literal.
    let mut still_valid = [0; 3];
    let mut open = [0; 3];
    let mut emptied = 0;
    // Go forms of the literals that must be reported.
    let mut stale_go_forms = BTreeSet::new();
    for _ in 0..256 {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let i = c.lang.family();
        let found = missing_fields(&c.files());
        let use_path = c.lang.paths()[1];
        reported[i] += usize::from(!found.is_empty());
        in_use_file[i] += usize::from(found.iter().any(|f| f.path.as_deref() == Some(use_path)));
        // Literals the other side wrote for the old fields and the merge kept.
        let merged = c.literals(Merged);
        let kept: Vec<_> = merged
            .iter()
            .filter(|l| l.fn_name.starts_with("make") && !l.style.decoy && !l.style.adapted)
            .collect();
        let compile = |l: &&Literal| !l.skipped(c.lang) && compiles(c.lang, &l.values, &c.new);
        valid[i] += usize::from(merged.iter().any(|l| !l.style.decoy && compile(&l)));
        still_valid[i] += usize::from(kept.iter().any(compile));
        open[i] += usize::from(kept.iter().any(|l| l.style.open));
        if c.lang == Go {
            stale_go_forms.extend(kept.iter().filter(|l| !compile(l)).map(|l| l.form(Go)));
        }
        // The removed field is still set, and the empty type accepts it.
        emptied += usize::from(
            c.lang.is_ts()
                && c.new.is_empty()
                && kept.iter().any(|l| {
                    !l.skipped(c.lang) && matches!(&l.values, Values::Keys(k) if !k.is_empty())
                }),
        );
    }
    eprintln!(
        "reported {reported:?}, in use file {in_use_file:?}, valid {valid:?}, \
         still valid {still_valid:?}, open {open:?}, emptied {emptied}, \
         stale Go forms {stale_go_forms:?}"
    );
    assert!(reported.iter().all(|n| *n >= 10));
    assert!(in_use_file.iter().all(|n| *n >= 5));
    assert!(valid.iter().all(|n| *n >= 10));
    assert!(still_valid[1] >= 10 && still_valid[2] >= 10);
    assert!(open[0] > 0 && open[2] > 0 && emptied > 0);
    assert!((GO_ELIDED..GO_FORMS).all(|form| stale_go_forms.contains(&form)));
}
