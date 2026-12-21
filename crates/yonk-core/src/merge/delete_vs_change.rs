//! Generator for delete-versus-change merges, shared by the property tests
//! (`merge::delete_vs_change_tests`) and the `delete_vs_change` fuzz target
//! (`fuzz/fuzz_targets/delete_vs_change.rs` includes this file by path, so it
//! uses `std` only).
//!
//! One side deletes a function or method (sometimes with the import only it
//! uses); the other side changes that same code: edits it, moves it, renames
//! it, wraps it in a block, module or class, unwraps it from a block, turns
//! it into a closure (Go) or a method into a function. Either side may also
//! edit an unrelated function. For TypeScript, JavaScript, Python, Go, Rust and Java.
//!
//! The merge of such a case must conflict, or be clean exactly where git's
//! line merge is clean and equal to it: never a clean merge that silently
//! drops the change or keeps the code without its import.

/// A language the generator writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Py,
    Ts,
    Js,
    Go,
    Rust,
    Java,
}

/// What the changing side does to the target function's position or shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Same place, same name (an edit is then forced).
    Stay,
    /// Moved to the start of its scope.
    MoveFirst,
    /// Moved to the end of its scope.
    MoveLast,
    /// Renamed in place.
    Rename,
    /// Wrapped in a block or Rust module in place.
    Wrap,
    /// Wrapped in a block or Rust module at the end of the file.
    WrapLast,
    /// Moved into a new class or Rust impl.
    IntoClass,
    /// Moved out of a block or module to the top level.
    Unwrap,
    /// Go: `func f(..)` becomes `var f = func(..)`.
    Closure,
    /// A method moves to top level or the enclosing Java class.
    OutOfClass,
}

/// One generated merge.
#[derive(Debug, Clone)]
pub struct Case {
    pub path: &'static str,
    pub base: String,
    pub ours: String,
    pub theirs: String,
    /// Short description, for failure messages.
    pub label: String,
    /// Whether the changing side really changed the target (a move to
    /// where it already was, without an edit, changes nothing).
    pub changed: bool,
    /// When the changing side left the target alone and the two sides'
    /// other edits don't collide: the one right merge, the deleting side's
    /// file with the other side's edit.
    pub want: Option<String>,
}

/// Reads choices from fuzzer or proptest bytes; runs dry as zeros.
struct Choices<'a>(&'a [u8]);

impl Choices<'_> {
    fn pick(&mut self, n: usize) -> usize {
        match self.0.split_first() {
            Some((&b, rest)) => {
                self.0 = rest;
                usize::from(b) % n.max(1)
            }
            None => 0,
        }
    }

    fn flag(&mut self) -> bool {
        self.pick(2) == 1
    }
}

/// One function or method: its index (names it and its import), the name
/// it carries, and which of its three body lines were edited.
#[derive(Debug, Clone)]
struct Func {
    i: usize,
    name: String,
    edits: [bool; 3],
}

impl Func {
    fn new(i: usize) -> Self {
        Self {
            i,
            name: format!("f{i}"),
            edits: [false; 3],
        }
    }
}

/// How a function is written: top-level function, method of `Box`, or Go
/// closure variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Function,
    Method,
    Closure,
}

fn indent_unit(lang: Lang) -> &'static str {
    match lang {
        Lang::Py | Lang::Rust | Lang::Java => "    ",
        Lang::Ts | Lang::Js => "  ",
        Lang::Go => "\t",
    }
}

/// `f`'s source text, every line prefixed with `ind`.
fn render_func(lang: Lang, form: Form, f: &Func, ind: &str, export: bool) -> String {
    let i = f.i;
    let name = &f.name;
    let tag = if f.edits[0] { 7 } else { 0 };
    let op = if f.edits[1] { '-' } else { '+' };
    let ret = if f.edits[2] { " * 2" } else { "" };
    let inner = indent_unit(lang);
    let ex = if export { "export " } else { "" };
    let (header, body, close): (String, [String; 3], Option<&str>) = match lang {
        Lang::Py => (
            match form {
                Form::Method => format!("def {name}(self, a):"),
                _ => format!("def {name}(a):"),
            },
            [
                format!("b = dep{i}(a, {tag})"),
                format!("c = b {op} {i}"),
                format!("return c{ret}"),
            ],
            None,
        ),
        Lang::Ts | Lang::Js => {
            let sig = if lang == Lang::Ts {
                "(a: number): number"
            } else {
                "(a)"
            };
            (
                match form {
                    Form::Method => format!("{name}{sig} {{"),
                    _ => format!("{ex}function {name}{sig} {{"),
                },
                [
                    format!("const b = dep{i}(a, {tag});"),
                    format!("const c = b {op} {i};"),
                    format!("return c{ret};"),
                ],
                Some("}"),
            )
        }
        Lang::Rust => (
            match form {
                Form::Method => format!("fn {name}(&self, a: i64) -> i64 {{"),
                _ => format!("pub fn {name}(a: i64) -> i64 {{"),
            },
            [
                format!("let b = dep{i}(a, {tag});"),
                format!("let c = b {op} {i};"),
                format!("c{ret}"),
            ],
            Some("}"),
        ),
        Lang::Java => (
            format!("static int {name}(int a) {{"),
            [
                format!("int b = dep{i}(a, {tag});"),
                format!("int c = b {op} {i};"),
                format!("return c{ret};"),
            ],
            Some("}"),
        ),
        Lang::Go => (
            match form {
                Form::Method => format!("func (x *Box) {name}(a int) int {{"),
                Form::Closure => format!("var {name} = func(a int) int {{"),
                Form::Function => format!("func {name}(a int) int {{"),
            },
            [
                format!("b := dep{i}.F(a, {tag})"),
                format!("c := b {op} {i}"),
                format!("return c{ret}"),
            ],
            Some("}"),
        ),
    };
    let mut s = format!("{ind}{header}\n");
    for line in body {
        s.push_str(&format!("{ind}{inner}{line}\n"));
    }
    if let Some(close) = close {
        s.push_str(&format!("{ind}{close}\n"));
    }
    s
}

fn import(lang: Lang, i: usize) -> String {
    match lang {
        Lang::Py => format!("from .m{i} import dep{i}\n"),
        Lang::Ts | Lang::Js => format!("import {{ dep{i} }} from \"./m{i}\";\n"),
        Lang::Rust => format!("use crate::m{i}::dep{i};\n"),
        Lang::Java => format!("import static m{i}.Dep.dep{i};\n"),
        Lang::Go => format!("\t\"example.com/dep{i}\"\n"),
    }
}

/// One top-level part of a file.
#[derive(Debug, Clone)]
enum Part {
    /// A function (or Go method/closure) at top level.
    Top(Func, Form),
    /// Functions in a block or Rust module.
    Block(Vec<Func>),
    /// A class holding one function (`IntoClass`).
    Holder(Func),
}

/// One version of the file.
#[derive(Debug, Clone)]
struct File {
    imports: Vec<usize>,
    /// Functions layout: top-level parts. Methods layout: the class's
    /// members (Python may wrap a member in a block) for Python, TS and JS,
    /// and receiver methods for Go; `outside` holds parts after the class.
    parts: Vec<Part>,
    outside: Vec<Part>,
    methods: bool,
    trait_impl: bool,
}

const BLOCK_PY: &str = "if not TYPE_CHECKING:";
const BLOCK_ECMA: &str = "if (process.env.DEBUG) {";

fn render_part(lang: Lang, p: &Part, ind: &str, in_class: bool, out: &mut String) {
    let unit = indent_unit(lang);
    let sep = if lang == Lang::Py { "\n" } else { "" };
    match p {
        Part::Top(f, form) => {
            let form = if in_class { Form::Method } else { *form };
            let export = !in_class && matches!(lang, Lang::Ts | Lang::Js);
            out.push_str(&render_func(lang, form, f, ind, export));
        }
        Part::Block(fs) => {
            let deeper = format!("{ind}{unit}");
            let form = if in_class {
                Form::Method
            } else {
                Form::Function
            };
            match lang {
                Lang::Py => out.push_str(&format!("{ind}{BLOCK_PY}\n\n")),
                Lang::Rust => out.push_str("mod debug {\n"),
                Lang::Java | Lang::Go => unreachable!("no block shapes"),
                Lang::Ts | Lang::Js => out.push_str(&format!("{ind}{BLOCK_ECMA}\n")),
            }
            for (j, f) in fs.iter().enumerate() {
                if j > 0 {
                    out.push_str(&format!("\n{sep}"));
                }
                out.push_str(&render_func(lang, form, f, &deeper, false));
            }
            if lang != Lang::Py {
                out.push_str(&format!("{ind}}}\n"));
            }
        }
        Part::Holder(f) => {
            let deeper = format!("{ind}{unit}");
            match lang {
                Lang::Py => out.push_str(&format!("{ind}class Holder:\n")),
                Lang::Rust => out.push_str("impl Holder {\n"),
                Lang::Java => out.push_str(&format!("{ind}static class Holder {{\n")),
                Lang::Go => unreachable!("no holder shape"),
                Lang::Ts | Lang::Js => out.push_str(&format!("{ind}export class Holder {{\n")),
            }
            out.push_str(&render_func(lang, Form::Method, f, &deeper, false));
            if lang != Lang::Py {
                out.push_str(&format!("{ind}}}\n"));
            }
        }
    }
}

fn render(lang: Lang, file: &File) -> String {
    // Top-level separator: two blank lines in Python, one elsewhere.
    let top_sep = if lang == Lang::Py { "\n\n" } else { "\n" };
    let mut chunks: Vec<String> = Vec::new();
    let imports: String = file.imports.iter().map(|&i| import(lang, i)).collect();
    match lang {
        Lang::Go => {
            let mut head = String::from("package gen\n");
            if !imports.is_empty() {
                head.push_str(&format!("\nimport (\n{imports})\n"));
            }
            chunks.push(head);
        }
        Lang::Java => {
            let mut class =
                format!("package gen;\n\n{imports}\npublic class Box {{\n    int kind = 0;\n");
            if file.methods {
                class.push_str("\n    static class Inner {\n");
            }
            let ind = if file.methods { "        " } else { "    " };
            for p in &file.parts {
                class.push('\n');
                render_part(lang, p, ind, true, &mut class);
            }
            if file.methods {
                class.push_str("    }\n");
            }
            for p in &file.outside {
                class.push('\n');
                render_part(lang, p, "    ", true, &mut class);
            }
            class.push_str("}\n");
            return class;
        }
        _ if !imports.is_empty() => chunks.push(imports),
        _ => {}
    }
    let tops = |parts: &[Part], chunks: &mut Vec<String>| {
        for p in parts {
            let mut s = String::new();
            render_part(lang, p, "", false, &mut s);
            chunks.push(s);
        }
    };
    if file.methods && lang != Lang::Go {
        let unit = indent_unit(lang);
        let mut class = match lang {
            Lang::Py => String::from("class Box:\n    kind = 0\n"),
            Lang::Rust => {
                chunks.push(String::from("pub struct Bx;\n"));
                let prefix = if file.trait_impl { "Run for " } else { "" };
                format!("impl {prefix}Bx {{\n")
            }
            _ => String::from("export class Box {\n  kind = 0;\n"),
        };
        for p in &file.parts {
            class.push('\n');
            render_part(lang, p, unit, true, &mut class);
        }
        if lang != Lang::Py {
            class.push_str("}\n");
        }
        chunks.push(class);
    } else {
        if file.methods {
            chunks.push(String::from("type Box struct{}\n"));
        }
        tops(&file.parts, &mut chunks);
    }
    tops(&file.outside, &mut chunks);
    chunks.join(top_sep)
}

/// Edit body line `line` of the function with index `i`, wherever it is.
fn edit(file: &mut File, i: usize, line: usize) {
    let all = file.parts.iter_mut().chain(file.outside.iter_mut());
    for p in all {
        let fs: Vec<&mut Func> = match p {
            Part::Top(f, _) | Part::Holder(f) => vec![f],
            Part::Block(fs) => fs.iter_mut().collect(),
        };
        for f in fs {
            if f.i == i {
                f.edits[line % 3] = true;
            }
        }
    }
}

/// Remove function `i`'s part (or its slot in a block; an emptied block
/// goes too). Returns the removed function.
fn take(parts: &mut Vec<Part>, i: usize) -> Option<(usize, Func, bool)> {
    for (pos, p) in parts.iter_mut().enumerate() {
        match p {
            Part::Top(f, _) | Part::Holder(f) if f.i == i => {
                let f = f.clone();
                parts.remove(pos);
                return Some((pos, f, false));
            }
            Part::Block(fs) => {
                if let Some(j) = fs.iter().position(|f| f.i == i) {
                    let f = fs.remove(j);
                    if fs.is_empty() {
                        parts.remove(pos);
                    }
                    return Some((pos, f, true));
                }
            }
            _ => {}
        }
    }
    None
}

/// Build one delete-versus-change case from arbitrary bytes.
pub fn case(bytes: &[u8]) -> Case {
    let mut c = Choices(bytes);
    // Byte 16 is beyond every legacy choice, preserving existing seeds.
    let lp = c.pick(4);
    let lang = match bytes.get(16).map_or(0, |b| b % 3) {
        1 => Lang::Rust,
        2 => Lang::Java,
        _ => [Lang::Py, Lang::Ts, Lang::Js, Lang::Go][lp],
    };
    let methods = c.flag();
    let n = 2 + c.pick(4);
    let k = c.pick(n);
    let trait_impl = lang == Lang::Rust && methods && lp >= 2;
    let base_wrapped = !methods && !matches!(lang, Lang::Go | Lang::Java) && c.flag();
    let shapes: &[Shape] = match (lang, methods) {
        (Lang::Go, false) => &[
            Shape::Stay,
            Shape::MoveFirst,
            Shape::MoveLast,
            Shape::Rename,
            Shape::Closure,
        ],
        (Lang::Java, false) => &[
            Shape::Stay,
            Shape::MoveFirst,
            Shape::MoveLast,
            Shape::Rename,
            Shape::IntoClass,
        ],
        (Lang::Py, true) => &[
            Shape::Stay,
            Shape::MoveFirst,
            Shape::MoveLast,
            Shape::Rename,
            Shape::Wrap,
            Shape::OutOfClass,
        ],
        (_, true) => &[
            Shape::Stay,
            Shape::MoveFirst,
            Shape::MoveLast,
            Shape::Rename,
            Shape::OutOfClass,
        ],
        (_, false) if base_wrapped => &[
            Shape::Stay,
            Shape::MoveFirst,
            Shape::MoveLast,
            Shape::Rename,
            Shape::Unwrap,
        ],
        (_, false) => &[
            Shape::Stay,
            Shape::MoveFirst,
            Shape::MoveLast,
            Shape::Rename,
            Shape::Wrap,
            Shape::WrapLast,
            Shape::IntoClass,
        ],
    };
    let shape = shapes[c.pick(shapes.len())];
    // Edit the target too? A shape that keeps it as is must edit it.
    let target_edit = match c.pick(4) {
        3 if shape != Shape::Stay => None,
        l => Some(l % 3),
    };
    let drop_import = c.flag();
    let deleter_edit = c.flag().then(|| (c.pick(n), c.pick(3)));
    let changer_edit = c.flag().then(|| (c.pick(n), c.pick(3)));
    let swap = c.flag();

    let all: Vec<usize> = (0..n).collect();
    let form = if methods && lang == Lang::Go {
        Form::Method
    } else {
        Form::Function
    };
    let mut base = File {
        imports: all.clone(),
        parts: all.iter().map(|&i| Part::Top(Func::new(i), form)).collect(),
        outside: Vec::new(),
        methods,
        trait_impl,
    };
    if base_wrapped {
        base.parts[k] = Part::Block(vec![Func::new(k)]);
    }

    // The deleting side.
    let mut deleter = base.clone();
    take(&mut deleter.parts, k);
    if drop_import {
        deleter.imports.retain(|&i| i != k);
    }
    if let Some((j, l)) = deleter_edit.filter(|&(j, _)| j != k) {
        edit(&mut deleter, j, l);
    }

    // The changing side.
    let mut changer = base.clone();
    if let Some((j, l)) = changer_edit.filter(|&(j, _)| j != k) {
        edit(&mut changer, j, l);
    }
    let untouched = changer.clone();
    let (pos, mut f, _) = take(&mut changer.parts, k).unwrap_or((0, Func::new(k), false));
    if let Some(l) = target_edit {
        f.edits[l] = true;
    }
    if shape == Shape::Rename {
        f.name = format!("renamed{k}");
    }
    let here = Part::Top(f.clone(), form);
    let wrapped = Part::Block(vec![f.clone()]);
    let pos = pos.min(changer.parts.len());
    match shape {
        Shape::Stay | Shape::Rename if base_wrapped => changer.parts.insert(pos, wrapped),
        Shape::Stay | Shape::Rename => changer.parts.insert(pos, here),
        Shape::MoveFirst if base_wrapped => changer.parts.insert(0, wrapped),
        Shape::MoveFirst => changer.parts.insert(0, here),
        Shape::MoveLast if base_wrapped => changer.parts.push(wrapped),
        Shape::MoveLast => changer.parts.push(here),
        Shape::Wrap => changer.parts.insert(pos, wrapped),
        Shape::WrapLast => changer.outside.push(wrapped),
        Shape::IntoClass => changer.parts.insert(pos, Part::Holder(f.clone())),
        Shape::Unwrap => changer.parts.insert(pos, here),
        Shape::Closure => changer
            .parts
            .insert(pos, Part::Top(f.clone(), Form::Closure)),
        Shape::OutOfClass => changer.outside.push(Part::Top(f.clone(), Form::Function)),
    }

    let path = match lang {
        Lang::Py => "m.py",
        Lang::Ts => "m.ts",
        Lang::Js => "m.js",
        Lang::Go => "m.go",
        Lang::Rust => "m.rs",
        Lang::Java => "m.java",
    };
    let (d, ch) = (render(lang, &deleter), render(lang, &changer));
    let changed = ch != render(lang, &untouched);
    let collide = match (deleter_edit, changer_edit) {
        (Some((a, la)), Some((b, lb))) => a == b && a != k && la % 3 != lb % 3,
        _ => false,
    };
    let want = (!changed && !collide).then(|| {
        let mut w = deleter.clone();
        if let Some((j, l)) = changer_edit.filter(|&(j, _)| j != k) {
            edit(&mut w, j, l);
        }
        render(lang, &w)
    });
    let label = format!(
        "{lang:?} methods={methods} n={n} k={k} base_wrapped={base_wrapped} {shape:?} \
         target_edit={target_edit:?} drop_import={drop_import} deleter_edit={deleter_edit:?} \
         changer_edit={changer_edit:?} swap={swap} trait_impl={trait_impl}"
    );
    let (ours, theirs) = if swap { (ch, d) } else { (d, ch) };
    Case {
        path,
        base: render(lang, &base),
        ours,
        theirs,
        label,
        changed,
        want,
    }
}
