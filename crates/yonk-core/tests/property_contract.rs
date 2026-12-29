//! Check contract changes (`headsup/contract.rs`) against a model of each
//! file: the edit made to the model says what must be reported, and bodies,
//! comments, layout and order must never be.
use proptest::{
    prelude::*,
    sample::Index,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::headsup::contract::{contract_changes, ContractKind};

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
enum Lang {
    Ts,
    Py,
    Go,
    Rust,
    Java,
}
use Lang::*;

const LANGS: [Lang; 5] = [Ts, Py, Go, Rust, Java];

/// String defaults (TypeScript and Python), as written in the source. Several
/// differ only in whitespace or in the text beside an escape.
const DEFAULTS: [&str; 6] = [
    r#""""#, r#"" ""#, r#"",""#, r#"", ""#, r#""a\n""#, r#""b\n""#,
];

impl Lang {
    fn path(self) -> &'static str {
        match self {
            Ts => "x.ts",
            Py => "x.py",
            Go => "x.go",
            Rust => "x.rs",
            Java => "Host.java",
        }
    }

    /// Types of parameters, fields and results. No generated type is named,
    /// so an edited type never changes another signature.
    fn types(self) -> [&'static str; 6] {
        match self {
            Ts => [
                "number",
                "string",
                "Map<string, number>",
                r#""x""#,
                r#""x ""#,
                "(n: number) => void",
            ],
            Py => [
                "int",
                "str",
                "dict[str, int]",
                r#"Literal["x"]"#,
                r#"Literal["x "]"#,
                "tuple[int,]",
            ],
            Go => [
                "int",
                "string",
                "[]byte",
                "map[string]int",
                "Pair[string, int]",
                "func(int) error",
            ],
            Rust => [
                "u8",
                "String",
                "Map<u8, u16>",
                "(u8,)",
                "&'static str",
                "[u8; 4]",
            ],
            Java => [
                "int",
                "String",
                "long[]",
                "Map<String, Integer>",
                "List<String>",
                "boolean",
            ],
        }
    }

    fn comment(self, multi: bool) -> &'static str {
        match self {
            Py => "# note, (a",
            _ if multi => "// note, (a",
            _ => "/* note, (a */",
        }
    }
}

#[derive(Clone, Debug)]
struct Param {
    name: String,
    ty: usize,
    /// Index into `DEFAULTS`; rendered in TypeScript and Python only.
    default: Option<usize>,
}

#[derive(Clone, Debug)]
struct Func {
    name: String,
    method: bool,
    generic: bool,
    params: Vec<Param>,
    ret: Option<usize>,
    body: Vec<u8>,
}

#[derive(Clone, Debug)]
struct Field {
    name: String,
    ty: usize,
    /// `?` in TypeScript, a default in Python; no meaning elsewhere.
    optional: bool,
}

#[derive(Clone, Debug)]
struct Ty {
    name: String,
    /// Which kind of type to declare; see `Lang::render_type`.
    form: usize,
    fields: Vec<Field>,
}

#[derive(Clone, Debug)]
struct File {
    funcs: Vec<Func>,
    types: Vec<Ty>,
}

/// How one item is laid out; the default is plain.
#[derive(Clone, Copy, Debug, Default)]
struct Noise {
    /// One entry per line, with a trailing comma where the language has one.
    multi: bool,
    comments: bool,
    spaces: bool,
    /// Python: break lines with a backslash.
    continued: bool,
}

/// The layout of each item, functions first, and whether to reverse them.
#[derive(Clone, Debug, Default)]
struct Layout {
    noise: Vec<Noise>,
    reverse: bool,
}

/// `items` between a pair of brackets.
fn list(lang: Lang, items: &[String], n: Noise, trailing: bool) -> String {
    if n.multi {
        let note = if n.comments { lang.comment(true) } else { "" };
        let mut s = format!(" {note}\n");
        for (i, item) in items.iter().enumerate() {
            let comma = if trailing || i + 1 < items.len() {
                ","
            } else {
                ""
            };
            s.push_str(&format!("        {item}{comma} {note}\n"));
        }
        return s;
    }
    let gap = match lang {
        Py if n.continued => " \\\n        ".to_string(),
        Py => " ".to_string(),
        _ if n.comments => format!(" {} ", lang.comment(false)),
        _ => " ".to_string(),
    };
    let s = items.join(&format!(",{gap}"));
    if n.comments || n.continued {
        format!("{gap}{s}{gap}")
    } else {
        s
    }
}

impl Lang {
    /// A type; with a layout of one entry per line its arguments are broken
    /// over lines too, as rustfmt and gofmt do.
    fn ty(self, i: usize, n: Noise) -> String {
        let t = self.types()[i];
        let brackets = [('<', '>'), ('[', ']')];
        if n.multi {
            for (open, close) in brackets {
                let Some((head, rest)) = t.split_once(open) else {
                    continue;
                };
                let Some(args) = rest.strip_suffix(close).filter(|a| a.contains(", ")) else {
                    continue;
                };
                let args: Vec<String> = args.split(", ").map(str::to_string).collect();
                let trailing = matches!(self, Rust | Go);
                return format!("{head}{open}{}{close}", list(self, &args, n, trailing));
            }
        }
        t.to_string()
    }

    fn param(self, p: &Param, n: Noise) -> String {
        let (name, ty) = (&p.name, self.ty(p.ty, n));
        let s = if n.spaces { "  " } else { "" };
        let default = p
            .default
            .map_or_else(String::new, |d| format!(" ={s} {}", DEFAULTS[d]));
        match self {
            Ts => format!("{name}{s}: {ty}{default}"),
            Py if n.continued => format!("{name}: \\\n            {ty}{default}"),
            Py => format!("{name}{s}: {ty}{default}"),
            Go => format!("{name} {s}{ty}"),
            Rust => format!("{name}{s}: {ty}"),
            Java => format!("{ty} {s}{name}"),
        }
    }

    fn body(self, f: &Func, n: Noise, indent: &str) -> String {
        let mut s = String::new();
        for k in &f.body {
            let end = if matches!(self, Py | Go) { "" } else { ";" };
            if n.comments {
                s.push_str(&format!("{indent}{}\n", self.comment(true)));
            }
            s.push_str(&format!("{indent}emit({k}){end}\n"));
        }
        if self == Py {
            s.push_str(&format!("{indent}return None\n"));
        }
        s
    }

    fn func(self, f: &Func, n: Noise) -> String {
        let name = &f.name;
        let mut params: Vec<String> = f.params.iter().map(|p| self.param(p, n)).collect();
        if f.method {
            match self {
                Py => params.insert(0, "self".into()),
                Rust => params.insert(0, "&self".into()),
                _ => (),
            }
        }
        let params = list(self, &params, n, self != Java);
        let generics = |items: [&str; 2], open, close| {
            if f.generic {
                let items = items.map(str::to_string);
                format!("{open}{}{close}", list(self, &items, n, self != Java))
            } else {
                String::new()
            }
        };
        let ret = f.ret.map(|r| self.ty(r, n));
        let pad = if f.method && self != Go { "    " } else { "" };
        let body = self.body(f, n, &format!("{pad}    "));
        let note = if n.comments {
            format!("{pad}{}\n", self.comment(true))
        } else {
            String::new()
        };
        let code = match self {
            Ts => {
                let g = generics(["T", "U"], "<", ">");
                let ret = ret.map_or_else(String::new, |r| format!(": {r}"));
                let word = if f.method { "" } else { "export function " };
                format!("{word}{name}{g}({params}){ret} {{\n{body}{pad}}}\n")
            }
            Py => {
                let ret = ret.map_or_else(String::new, |r| format!(" -> {r}"));
                format!("def {name}({params}){ret}:\n{body}")
            }
            Go => {
                let g = generics(["T any", "U any"], "[", "]");
                let host = if f.method { "(h *Host) " } else { "" };
                // Every other result is a pair, which gofmt may break up.
                let ret = match (f.ret, ret) {
                    (Some(i), Some(r)) if i % 2 == 1 => {
                        format!(" ({})", list(self, &[r, "error".into()], n, true))
                    }
                    (_, r) => r.map_or_else(String::new, |r| format!(" {r}")),
                };
                format!("func {host}{name}{g}({params}){ret} {{\n{body}}}\n")
            }
            Rust => {
                let g = generics(["T", "U"], "<", ">");
                let ret = ret.map_or_else(String::new, |r| format!(" -> {r}"));
                let bounds = generics(["T: Clone", "U: Copy"], "\nwhere ", "\n");
                format!("pub fn {name}{g}({params}){ret}{bounds} {{\n{body}{pad}}}\n")
            }
            Java => {
                let g = generics(["T", "U"], "<", "> ");
                let ret = ret.unwrap_or_else(|| "void".into());
                format!("public {g}{ret} {name}({params}) {{\n{body}{pad}}}\n")
            }
        };
        format!("{note}{pad}{code}")
    }

    /// TypeScript: interface, object type alias, class. Python: class. Go:
    /// struct, interface. Rust: struct, enum. Java: class, record.
    fn render_type(self, t: &Ty, n: Noise) -> String {
        let name = &t.name;
        let form = self.form(t);
        let gap = if n.spaces { "  " } else { " " };
        let note = if n.comments { self.comment(true) } else { "" };
        let fields = t.fields.iter().map(|f| {
            let (field, ty) = (&f.name, self.ty(f.ty, n));
            match (self, form) {
                (Ts, _) => {
                    let q = if f.optional { "?" } else { "" };
                    format!("{field}{q}:{gap}{ty};")
                }
                (Py, _) if f.optional => format!("{field}:{gap}{ty} = make()"),
                (Py, _) => format!("{field}:{gap}{ty}"),
                (Go, 0) => format!("{field}{gap}{ty}"),
                (Go, _) => format!("{field}() {ty}"),
                (Rust, 0) => format!("pub {field}:{gap}{ty},"),
                (Rust, _) => format!("{field}({ty}),"),
                (Java, 0) => format!("public {ty}{gap}{field};"),
                (Java, _) => format!("{ty}{gap}{field}"),
            }
        });
        let note_line = if n.comments {
            format!("{note}\n")
        } else {
            String::new()
        };
        if (self, form) == (Java, 1) {
            let parts = list(self, &fields.collect::<Vec<_>>(), n, false);
            return format!("{note_line}record {name}({parts}) {{\n}}\n");
        }
        let blank = if n.multi { "\n" } else { "" };
        let mut body: String = fields.map(|f| format!("    {f} {note}\n{blank}")).collect();
        let (open, close) = match (self, form) {
            (Ts, 0) => (format!("export interface {name} {{"), "}\n"),
            (Ts, 1) => (format!("export type {name} = {{"), "};\n"),
            (Ts, _) => (format!("export class {name} {{"), "}\n"),
            (Py, _) => (format!("class {name}:"), ""),
            (Go, 0) => (format!("type {name} struct {{"), "}\n"),
            (Go, _) => (format!("type {name} interface {{"), "}\n"),
            (Rust, 0) => (format!("pub struct {name} {{"), "}\n"),
            (Rust, _) => (format!("pub enum {name} {{"), "}\n"),
            (Java, _) => (format!("class {name} {{"), "}\n"),
        };
        if self == Py && t.fields.is_empty() {
            body.push_str("    pass\n");
        }
        format!("{note_line}{open}\n{body}{close}")
    }

    fn form(self, t: &Ty) -> usize {
        t.form
            % match self {
                Ts => 3,
                Py => 1,
                Go | Rust | Java => 2,
            }
    }

    fn render(self, file: &File, layout: &Layout) -> String {
        let noise = |i: usize| layout.noise.get(i).copied().unwrap_or_default();
        let (mut methods, mut items) = (Vec::new(), Vec::new());
        for (i, f) in file.funcs.iter().enumerate() {
            let text = self.func(f, noise(i));
            if f.method && self != Go {
                methods.push(text);
            } else {
                items.push(text);
            }
        }
        for (i, t) in file.types.iter().enumerate() {
            items.push(self.render_type(t, noise(FUNCS + i)));
        }
        if layout.reverse {
            methods.reverse();
            items.reverse();
        }
        let methods = methods.join("\n");
        let (top, host) = match self {
            Ts => ("", format!("export class Host {{\n{methods}}}\n")),
            Py => ("", format!("class Host:\n    size = 1\n\n{methods}")),
            Go => ("package p\n\n", "type Host struct{}\n".to_string()),
            Rust => (
                "",
                format!("pub struct Host;\n\nimpl Host {{\n{methods}}}\n"),
            ),
            Java => (
                "package p;\n\n",
                format!("public class Host {{\n{methods}}}\n"),
            ),
        };
        format!("{top}{host}\n{}", items.join("\n\n"))
    }

    fn entity(self, f: &Func) -> String {
        if f.method {
            format!("Host.{}", f.name)
        } else {
            f.name.clone()
        }
    }
}

const FUNCS: usize = 4;
const TYPES: usize = 3;
const ITEMS: usize = FUNCS + TYPES;

/// A file for `lang`. Every name in it is unique.
fn file(lang: Lang) -> impl Strategy<Value = File> {
    let param = (0usize..6, prop::option::of(0..DEFAULTS.len()));
    let func = (
        prop::bool::ANY,
        prop::bool::ANY,
        prop::collection::vec(param, 0..4),
        prop::option::of(0usize..6),
        prop::collection::vec(any::<u8>(), 0..5),
    );
    let ty = (
        0usize..6,
        prop::collection::vec((0usize..6, any::<bool>()), 1..4),
    );
    (
        prop::collection::vec(func, 2..=FUNCS),
        prop::collection::vec(ty, 1..=TYPES),
    )
        .prop_map(move |(funcs, types)| File {
            funcs: funcs
                .into_iter()
                .zip(["Alpha", "Bravo", "Carol", "Delta"])
                .map(|((method, generic, params, ret, body), name)| {
                    // Every Java function is a method.
                    let method = method || lang == Java;
                    Func {
                        name: name.into(),
                        method,
                        // Go methods have no type parameters of their own.
                        generic: generic && lang != Py && !(lang == Go && method),
                        params: params
                            .into_iter()
                            .enumerate()
                            .map(|(i, (ty, default))| Param {
                                name: format!("p{i}"),
                                ty,
                                default: default.filter(|_| matches!(lang, Ts | Py)),
                            })
                            .collect(),
                        ret,
                        body,
                    }
                })
                .collect(),
            types: types
                .into_iter()
                .zip(["User", "Order", "Item"])
                .map(|((form, fields), name)| Ty {
                    name: name.into(),
                    form,
                    fields: fields
                        .into_iter()
                        .enumerate()
                        .map(|(i, (ty, optional))| Field {
                            name: format!("F{i}"),
                            ty,
                            optional,
                        })
                        .collect(),
                })
                .collect(),
        })
}

fn layout() -> impl Strategy<Value = Layout> {
    let noise = any::<[bool; 4]>().prop_map(|[multi, comments, spaces, continued]| Noise {
        multi,
        comments,
        spaces,
        continued,
    });
    (prop::collection::vec(noise, ITEMS), any::<bool>())
        .prop_map(|(noise, reverse)| Layout { noise, reverse })
}

/// A new body per function; `None` keeps it.
type Bodies = Vec<Option<Vec<u8>>>;

fn bodies() -> impl Strategy<Value = Bodies> {
    prop::collection::vec(
        prop::option::of(prop::collection::vec(any::<u8>(), 0..5)),
        FUNCS,
    )
}

fn change_bodies(file: &mut File, bodies: &Bodies) {
    for (f, new) in file.funcs.iter_mut().zip(bodies) {
        if let Some(new) = new {
            f.body = new.clone();
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Add,
    Remove,
    Rename,
    Retype,
    Default,
    Return,
    RenameEntity,
    DeleteEntity,
}

#[derive(Clone, Debug)]
struct Edit {
    op: Op,
    /// Which function or type.
    target: Index,
    /// Which parameter or field, and which new type.
    at: Index,
    ty: Index,
    /// An added field is optional.
    optional: bool,
}

fn edit() -> impl Strategy<Value = Edit> {
    let op = prop::sample::select(vec![
        Op::Add,
        Op::Remove,
        Op::Rename,
        Op::Retype,
        Op::Default,
        Op::Return,
        Op::RenameEntity,
        Op::DeleteEntity,
    ]);
    (
        op,
        any::<Index>(),
        any::<Index>(),
        any::<Index>(),
        any::<bool>(),
    )
        .prop_map(|(op, target, at, ty, optional)| Edit {
            op,
            target,
            at,
            ty,
            optional,
        })
}

/// An index below `n` other than `old`.
fn other(old: usize, by: &Index, n: usize) -> usize {
    (old + 1 + by.index(n - 1)) % n
}

/// What one edit must be reported as.
#[derive(Debug, PartialEq)]
struct Expected {
    entity: String,
    /// `None`: the edit breaks nobody.
    kind: Option<ContractKind>,
    new_name: Option<String>,
    /// The edited item, as `Layout` counts them.
    item: usize,
}

/// Make one edit to `file`; an edit its target has nothing for adds instead.
fn apply(lang: Lang, file: &mut File, e: &Edit) -> Expected {
    let i = e.target.index(file.funcs.len() + file.types.len());
    let mut new_name = None;
    let Some(f) = file.funcs.get_mut(i) else {
        let i = i - file.funcs.len();
        return apply_type(lang, file, i, e);
    };
    let entity = lang.entity(f);
    let has = !f.params.is_empty();
    let at = e.at.index(f.params.len().max(1));
    let kind = match e.op {
        Op::DeleteEntity => {
            file.funcs.remove(i);
            Some(ContractKind::Removed)
        }
        Op::RenameEntity => {
            f.name = "Omega".into();
            new_name = Some(lang.entity(f));
            Some(ContractKind::Renamed)
        }
        Op::Return => {
            // 0 is no return type.
            let old = f.ret.map_or(0, |r| r + 1);
            f.ret = other(old, &e.ty, 7).checked_sub(1);
            Some(ContractKind::ReturnType)
        }
        Op::Remove if has => {
            f.params.remove(at);
            Some(ContractKind::Params)
        }
        Op::Retype if has => {
            let p = &mut f.params[at];
            p.ty = other(p.ty, &e.ty, 6);
            Some(ContractKind::Params)
        }
        Op::Rename if has => {
            f.params[at].name = "q".into();
            // Rust and Java callers pass arguments by position.
            (!matches!(lang, Rust | Java)).then_some(ContractKind::Params)
        }
        Op::Default if has && matches!(lang, Ts | Py) => {
            let p = &mut f.params[at];
            // The last index is no default.
            let n = DEFAULTS.len();
            let new = other(p.default.unwrap_or(n), &e.ty, n + 1);
            p.default = (new < n).then_some(new);
            Some(ContractKind::Params)
        }
        _ => {
            let p = Param {
                name: "q".into(),
                ty: e.ty.index(6),
                default: None,
            };
            f.params.insert(e.at.index(f.params.len() + 1), p);
            Some(ContractKind::Params)
        }
    };
    Expected {
        entity,
        kind,
        new_name,
        item: i,
    }
}

fn apply_type(lang: Lang, file: &mut File, i: usize, e: &Edit) -> Expected {
    let t = &mut file.types[i];
    let entity = t.name.clone();
    let mut new_name = None;
    let at = e.at.index(t.fields.len());
    let kind = match e.op {
        Op::DeleteEntity => {
            file.types.remove(i);
            Some(ContractKind::Removed)
        }
        Op::RenameEntity => {
            t.name = "Omega".into();
            new_name = Some("Omega".into());
            Some(ContractKind::Renamed)
        }
        Op::Remove => {
            t.fields.remove(at);
            Some(ContractKind::Fields)
        }
        Op::Rename => {
            t.fields[at].name = "Q".into();
            Some(ContractKind::Fields)
        }
        Op::Retype => {
            t.fields[at].ty = other(t.fields[at].ty, &e.ty, 6);
            Some(ContractKind::Fields)
        }
        Op::Add | Op::Default | Op::Return => {
            let f = Field {
                name: "Q".into(),
                ty: e.ty.index(6),
                optional: e.optional,
            };
            t.fields.insert(e.at.index(t.fields.len() + 1), f);
            let required = match (lang, lang.form(t)) {
                (Ts | Py, _) => !e.optional,
                // Keyed literals may omit a field; a Java constructor sets it.
                (Go | Java, 0) => false,
                // An interface method, a Rust field or variant, a component.
                (Go | Java | Rust, _) => true,
            };
            required.then_some(ContractKind::Fields)
        }
    };
    Expected {
        entity,
        kind,
        new_name,
        item: FUNCS + i,
    }
}

type Found = Vec<(String, ContractKind, Option<String>)>;

fn found(lang: Lang, base: &str, tip: &str) -> Found {
    contract_changes(lang.path(), base, tip, None)
        .unwrap()
        .into_iter()
        .map(|c| (c.entity, c.kind, c.new_name))
        .collect()
}

/// The edited file and what must be reported. Bodies and layout of the other
/// items change too; the edited one keeps its own, and so stays similar
/// enough to be paired when it is renamed.
fn edited(
    lang: Lang,
    file: &File,
    edit: &Edit,
    bodies: &Bodies,
    layout: &Layout,
) -> (String, Expected) {
    let mut tip = file.clone();
    let mut noise = layout.clone();
    let mut bodies = bodies.clone();
    let i = edit.target.index(file.funcs.len() + file.types.len());
    if let Some(b) = bodies.get_mut(i).filter(|_| i < file.funcs.len()) {
        *b = None;
    }
    change_bodies(&mut tip, &bodies);
    let want = apply(lang, &mut tip, edit);
    noise.noise[want.item] = Noise::default();
    if want.kind == Some(ContractKind::Removed) {
        // The items after it move up one, and keep their layout.
        let end = if want.item < FUNCS { FUNCS } else { ITEMS };
        noise.noise[want.item..end].rotate_left(1);
    }
    (lang.render(&tip, &noise), want)
}

const BROKEN: &str = "\n)]}((\n";

const GARBAGE: [&str; 9] = ["(", ")", "{", "}", "\"", ",", "\n", "\\\n", "é✓\0"];

fn damaged(text: &str, at: Index, garbage: &str, cut: bool) -> String {
    let mut at = at.index(text.len() + 1);
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let rest = if cut { "" } else { &text[at..] };
    format!("{}{garbage}{rest}", &text[..at])
}

/// `file` with new bodies, layout and order, and in TypeScript an optional
/// property added to every type.
fn noisy(lang: Lang, file: &File, bodies: &Bodies, layout: &Layout) -> String {
    let mut tip = file.clone();
    change_bodies(&mut tip, bodies);
    if lang == Ts {
        for t in &mut tip.types {
            t.fields.push(Field {
                name: "Q".into(),
                ty: 0,
                optional: true,
            });
        }
    }
    lang.render(&tip, layout)
}

macro_rules! per_language {
    ($($silent:ident, $reported:ident, $empty:ident, $damaged:ident: $lang:ident;)*) => {
        proptest! {
            #![proptest_config(config())]
            $(#[test]
            fn $silent(
                file in file($lang),
                bodies in bodies(),
                before in layout(),
                after in layout(),
            ) {
                let base = $lang.render(&file, &before);
                let tip = noisy($lang, &file, &bodies, &after);
                prop_assert_eq!(found($lang, &base, &tip), vec![], "{}\n=>\n{}", base, tip);
            }

            #[test]
            fn $reported(
                file in file($lang),
                edit in edit(),
                bodies in bodies(),
                layout in layout(),
            ) {
                let base = $lang.render(&file, &Layout::default());
                let (tip, want) = edited($lang, &file, &edit, &bodies, &layout);
                let Expected { entity, kind, new_name, .. } = want;
                let want: Found = kind.map(|k| (entity, k, new_name)).into_iter().collect();
                prop_assert_eq!(found($lang, &base, &tip), want, "{}\n=>\n{}", base, tip);
            }

            #[test]
            fn $empty(
                file in file($lang),
                edit in edit(),
                bodies in bodies(),
                layout in layout(),
            ) {
                let base = $lang.render(&file, &Layout::default());
                let (tip, _) = edited($lang, &file, &edit, &bodies, &layout);
                prop_assert_eq!(found($lang, &base, &base), vec![]);
                prop_assert_eq!(found($lang, &tip, &tip), vec![]);
                prop_assert_eq!(contract_changes("a.txt", &base, &tip, None), Ok(vec![]));
                let broken = |s: &str| format!("{s}{BROKEN}");
                prop_assert_eq!(found($lang, &broken(&base), &tip), vec![]);
                prop_assert_eq!(found($lang, &base, &broken(&tip)), vec![]);
            }

            #[test]
            fn $damaged(
                file in file($lang),
                edit in edit(),
                bodies in bodies(),
                layout in layout(),
                at in any::<Index>(),
                garbage in prop::collection::vec(prop::sample::select(&GARBAGE[..]), 0..6),
                cut in any::<bool>(),
            ) {
                let base = $lang.render(&file, &Layout::default());
                let (tip, _) = edited($lang, &file, &edit, &bodies, &layout);
                let garbage = garbage.concat();
                // What is left may still parse, so only returning is checked.
                found($lang, &damaged(&base, at, &garbage, cut), &tip);
                found($lang, &base, &damaged(&tip, at, &garbage, cut));
            })*
        }
    };
}

per_language! {
    noise_is_silent_ts, contract_edit_is_reported_ts, same_or_unreadable_is_empty_ts,
        damaged_ts: Ts;
    noise_is_silent_python, contract_edit_is_reported_python, same_or_unreadable_is_empty_python,
        damaged_python: Py;
    noise_is_silent_go, contract_edit_is_reported_go, same_or_unreadable_is_empty_go,
        damaged_go: Go;
    noise_is_silent_rust, contract_edit_is_reported_rust, same_or_unreadable_is_empty_rust,
        damaged_rust: Rust;
    noise_is_silent_java, contract_edit_is_reported_java, same_or_unreadable_is_empty_java,
        damaged_java: Java;
}

/// Equal texts return early and a file that does not parse is empty, so
/// silence proves something only for noise that changes a file still read:
/// deleting its first function must be seen through the noise.
#[test]
fn generator_reaches_contracts() {
    const KINDS: [ContractKind; 5] = [
        ContractKind::Params,
        ContractKind::ReturnType,
        ContractKind::Fields,
        ContractKind::Renamed,
        ContractKind::Removed,
    ];
    for lang in LANGS {
        let mut runner = TestRunner::new(config());
        let strategy = (file(lang), edit(), bodies(), layout(), layout());
        let (mut noise, mut silent, mut kinds) = (0, 0, [0; KINDS.len()]);
        for _ in 0..256 {
            let (file, edit, bodies, before, after) =
                strategy.new_tree(&mut runner).unwrap().current();
            let base = lang.render(&file, &before);
            let tip = noisy(lang, &file, &bodies, &after);
            let mut fewer = file.clone();
            let gone = lang.entity(&fewer.funcs.remove(0));
            let seen = |other: &str| {
                let fewer = lang.render(&fewer, &Layout::default());
                found(lang, other, &fewer).contains(&(gone.clone(), ContractKind::Removed, None))
            };
            noise += usize::from(base != tip && seen(&base) && seen(&tip));

            let base = lang.render(&file, &Layout::default());
            let (tip, want) = edited(lang, &file, &edit, &bodies, &after);
            silent += usize::from(want.kind.is_none());
            for (_, kind, _) in found(lang, &base, &tip) {
                for (k, n) in KINDS.iter().zip(&mut kinds) {
                    *n += usize::from(*k == kind);
                }
            }
        }
        assert!(noise >= 200, "{lang:?}: {noise} noise cases read");
        assert!(kinds.iter().all(|n| *n >= 10), "{lang:?}: {kinds:?}");
        assert!(silent >= 5, "{lang:?}: {silent} harmless contract edits");
    }
}
