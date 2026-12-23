//! Receiver types for the heads-up scan (bead yonk-vrhj): in `x.method`,
//! what type is `x`, when one file alone can tell?
//!
//! A member want (`Cart.charge`) used to count every `x.charge` in a file
//! that sees `Cart`. Now each receiver gets the set of types it may have:
//!
//! - an identifier: the types of every place in the file that binds that
//!   name (a typed declaration or parameter, an assignment from `new T()`,
//!   `T()`, `T{}` or a literal, a class or type definition, an import of a
//!   module). The file's bindings are merged without scopes, which only ever
//!   adds types. A binding the reader can't type (an untyped parameter, a
//!   destructuring, a loop variable, a call's result) makes the receiver
//!   [`Ty::Unknown`], and so does a name the file never binds;
//! - `this` (TS/JS) in a class body, and a method's `self`/`cls` (Python):
//!   the enclosing class;
//! - `this.field` (TS/JS): the field's annotation or initialiser, or a
//!   constructor parameter property's annotation; a field with no
//!   declaration, a same-named accessor or method, or a reassignment from
//!   a value the reader can't type makes it unknown. An unannotated field
//!   also counts writes to a same-named property anywhere in the file
//!   (subclasses, `a.cart = x`), and a placeholder initialiser (`null`,
//!   `{}`, a literal) types it unknown; writes from other files are unseen;
//! - `new T()`, `T()` (Python, a CapWords name), `T{}`/`&T{}` (Go), a
//!   literal, and `ns.T` with `ns` an imported module (TS/JS, Python).
//!   In TS/JS and Python a class is also a value: when `T` or `ns` is bound
//!   to one (`f(T) { new T() }`, `new this.T()`), it is unknown.
//!
//! The caller keeps a use unless every type is known and none of them is
//! the member's owner or related to it ([`keep`]). Unknown stays a match.

use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use super::Fam;

/// One possible type of a receiver.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Ty {
    /// Could be anything: the use is kept.
    Unknown,
    /// A literal, primitive, array, slice, map or function: never an
    /// instance of a user class.
    Builtin,
    /// A module or package.
    Module,
    /// A class, struct, interface or type, by its simple name.
    Named(String),
}

/// Whether a use with receiver types `tys` may reach a member of `owner`.
/// `related(n)` tells whether type `n` may be `owner`, a subtype or a
/// supertype of it; it is only asked about user type names.
pub(super) fn keep(fam: Fam, tys: &[Ty], owner: &str, related: impl FnMut(&str) -> bool) -> bool {
    if tys.is_empty() {
        return true;
    }
    let mut others: Vec<&str> = Vec::new();
    for t in tys {
        match t {
            Ty::Unknown => return true,
            Ty::Builtin | Ty::Module => {}
            Ty::Named(n) if n == owner => return true,
            Ty::Named(n) if builtin_type(fam, n) => {}
            Ty::Named(n) => others.push(n),
        }
    }
    others.into_iter().any(related)
}

/// Library types and globals that are never a user class.
fn builtin_type(fam: Fam, name: &str) -> bool {
    let list: &[&str] = match fam {
        Fam::Ts => &[
            "Array",
            "ReadonlyArray",
            "Map",
            "ReadonlyMap",
            "Set",
            "ReadonlySet",
            "WeakMap",
            "WeakSet",
            "Promise",
            "Date",
            "RegExp",
            "String",
            "Number",
            "Boolean",
            "Symbol",
            "BigInt",
            "Error",
            "JSON",
            "Math",
            "Reflect",
            "Intl",
            "console",
        ],
        Fam::Py => &[
            "str",
            "int",
            "float",
            "bool",
            "bytes",
            "bytearray",
            "complex",
            "list",
            "dict",
            "set",
            "frozenset",
            "tuple",
            "List",
            "Dict",
            "Set",
            "FrozenSet",
            "Tuple",
        ],
        Fam::Go => &[
            "bool",
            "string",
            "int",
            "int8",
            "int16",
            "int32",
            "int64",
            "uint",
            "uint8",
            "uint16",
            "uint32",
            "uint64",
            "uintptr",
            "float32",
            "float64",
            "complex64",
            "complex128",
            "byte",
            "rune",
            "error",
        ],
    };
    list.contains(&name)
}

/// Globals an unbound TS/JS receiver name means.
const TS_GLOBALS: [&str; 6] = ["console", "Math", "JSON", "Reflect", "Intl", "Promise"];

/// How one binding site types its name.
#[derive(Clone, Copy)]
enum Site<'t> {
    /// Untyped: anything.
    Unknown,
    /// A class or type definition of that name (a static member use).
    Class(&'t str),
    /// A type annotation node.
    Type(Node<'t>),
    /// A value expression node.
    Value(Node<'t>),
}

/// The types of each receiver in `objects` (nodes of the tree rooted at
/// `root`, parsed from `src`). `modules` are the file's names bound to a
/// whole module or package by an import.
pub(super) fn receiver_types<'t>(
    fam: Fam,
    root: Node<'t>,
    src: &'t str,
    objects: &[Node<'t>],
    modules: &HashSet<&str>,
) -> Vec<Vec<Ty>> {
    if objects.is_empty() {
        return Vec::new();
    }
    let text = |n: Node| src.get(n.byte_range()).unwrap_or_default();
    let objects: Vec<Node> = objects.iter().map(|&o| unwrap(fam, o)).collect();
    // Names whose bindings are needed.
    let need: HashSet<&str> = objects
        .iter()
        .filter(|o| o.kind() == "identifier")
        .map(|o| text(*o))
        .collect();
    // One walk of the file for the binding sites of those names, its type
    // parameters, type aliases and classes.
    let mut reader = Reader {
        fam,
        src,
        type_params: HashSet::new(),
        aliases: HashSet::new(),
        classes: HashSet::new(),
        rebound: HashSet::new(),
    };
    let mut sites: HashMap<&str, Vec<Site>> = HashMap::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        binding_sites(fam, n, src, &need, &mut sites, &mut reader);
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
    }
    let mut fields: HashMap<(usize, &str), Vec<Ty>> = HashMap::new();
    objects
        .iter()
        .map(|&obj| {
            let t = text(obj);
            let module = modules.contains(t);
            if module && obj.kind() != "identifier" {
                return vec![Ty::Module]; // Python's `import a.b`
            }
            match (fam, obj.kind()) {
                (Fam::Ts, "this") => return vec![ts_this(obj, src)],
                (Fam::Py, "identifier")
                    if (t == "self" || t == "cls") && !reader.rebound.contains(t) =>
                {
                    if let Some(c) = py_self(obj, src) {
                        return vec![c];
                    }
                }
                (_, "identifier") => {}
                (Fam::Ts, "member_expression") => {
                    if let Some(name) = this_field_name(obj, src) {
                        let Some(body) = ts_this_class(obj) else {
                            return vec![Ty::Unknown];
                        };
                        return fields
                            .entry((body.id(), name))
                            .or_insert_with(|| reader.this_field(body, name))
                            .clone();
                    }
                    return vec![reader.namespaced(obj, modules)];
                }
                (Fam::Py, "attribute") => return vec![reader.namespaced(obj, modules)],
                _ => return vec![reader.value_ty(obj)],
            }
            match sites.get(t) {
                Some(list) => {
                    let mut tys = reader.site_types(list);
                    // A local that shadows a module in some scope.
                    if module {
                        tys.push(Ty::Module);
                    }
                    tys
                }
                None if module => vec![Ty::Module],
                None if fam == Fam::Ts && TS_GLOBALS.contains(&t) => vec![Ty::Named(t.to_string())],
                None => vec![Ty::Unknown],
            }
        })
        .collect()
}

/// `(x)`, `x!` (TS) -> `x`.
fn unwrap(fam: Fam, mut n: Node) -> Node {
    while n.kind() == "parenthesized_expression"
        || (fam == Fam::Ts && n.kind() == "non_null_expression")
    {
        match n.named_child(0) {
            Some(inner) => n = inner,
            None => break,
        }
    }
    n
}

/// Reads types and values of one file.
struct Reader<'t> {
    fam: Fam,
    src: &'t str,
    /// Generic type parameters: a use typed by one is unknown.
    type_params: HashSet<&'t str>,
    /// Names that may stand for any class: type aliases and type variables
    /// (`type C = ...`, `T = TypeVar(...)`), and in TS/JS and Python the
    /// names bound to a value (`f(Cls) { new Cls() }`), as opposed to a class
    /// definition or an import.
    aliases: HashSet<&'t str>,
    /// Classes defined in the file (Python: `C()` builds one).
    classes: HashSet<&'t str>,
    /// Python names bound other than by a `def`'s parameters: a `self` among
    /// them (`self = other`, `lambda self: ..`) may not be the class.
    rebound: HashSet<&'t str>,
}

impl<'t> Reader<'t> {
    fn text(&self, n: Node) -> &'t str {
        self.src.get(n.byte_range()).unwrap_or_default()
    }

    /// A type name read from an annotation.
    fn named(&self, name: &str) -> Ty {
        if self.type_params.contains(name) || self.aliases.contains(name) {
            Ty::Unknown
        } else {
            Ty::Named(name.to_string())
        }
    }

    /// Whether `a.b.c` (the member access `n`) starts at a name that no
    /// value in the file is bound to: a module, so `c` is what it says.
    /// `this.Cls` and `opts.Cls` may hold any class.
    fn is_module_path(&self, n: Node) -> bool {
        let mut n = n;
        while let Some(o) = n.child_by_field_name("object") {
            n = o;
        }
        n.kind() == "identifier" && !self.aliases.contains(self.text(n))
    }

    /// The types of a name's binding sites.
    fn site_types(&self, list: &[Site<'t>]) -> Vec<Ty> {
        let mut tys = Vec::new();
        for s in list {
            match s {
                Site::Unknown => tys.push(Ty::Unknown),
                Site::Class(c) => tys.push(Ty::Named((*c).to_string())),
                Site::Type(n) => tys.extend(self.type_ty(*n)),
                Site::Value(n) => tys.push(self.value_ty(*n)),
            }
        }
        tys
    }

    /// The types of `this.<name>` in the class whose body is `body`.
    fn this_field(&self, body: Node<'t>, name: &str) -> Vec<Ty> {
        let mut sites: Vec<Site> = Vec::new();
        let mut declared = false;
        let mut c = body.walk();
        for m in body.named_children(&mut c) {
            match m.kind() {
                "public_field_definition" | "field_definition" => {
                    let key = m
                        .child_by_field_name("name")
                        .or_else(|| m.child_by_field_name("property"));
                    if key.map(|k| self.text(k)) != Some(name) {
                        continue;
                    }
                    declared = true;
                    let ty = m.child_by_field_name("type");
                    let val = m.child_by_field_name("value");
                    sites.push(match (ty, val) {
                        (Some(t), _) => Site::Type(t),
                        (None, Some(v)) => Site::Value(v),
                        _ => Site::Unknown,
                    });
                }
                "method_definition" | "method_signature" | "abstract_method_signature" => {
                    let Some(k) = m.child_by_field_name("name") else {
                        continue;
                    };
                    if self.text(k) == name {
                        sites.push(Site::Unknown);
                    }
                    if m.kind() == "method_definition" && self.text(k) == "constructor" {
                        if let Some(ps) = m.child_by_field_name("parameters") {
                            self.param_properties(ps, name, &mut sites, &mut declared);
                        }
                    }
                }
                _ => {}
            }
        }
        if !declared {
            return vec![Ty::Unknown];
        }
        let annotated = sites.iter().any(|s| matches!(s, Site::Type(_)));
        if annotated {
            self.field_writes(body, name, true, &mut sites);
        } else {
            // Without an annotation the file's own writes are all that say
            // what the field holds, and they may come from anywhere in it
            // (a subclass, `a.cart = x` outside the class).
            let mut root = body;
            while let Some(p) = root.parent() {
                root = p;
            }
            self.field_writes(root, name, false, &mut sites);
        }
        let mut tys = self.site_types(&sites);
        if !annotated {
            // `null`, `undefined`, `{}`, `0`: a placeholder, not a type.
            for t in &mut tys {
                if matches!(t, Ty::Builtin) {
                    *t = Ty::Unknown;
                }
            }
        }
        tys
    }

    /// Writes to `<this>.name` (or `<any>.name` when `this_only` is false)
    /// under `root`, as binding sites. Nested classes are skipped when
    /// `this_only`, since their `this` is another object.
    fn field_writes(&self, root: Node<'t>, name: &str, this_only: bool, sites: &mut Vec<Site<'t>>) {
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if this_only
                && n.id() != root.id()
                && matches!(
                    n.kind(),
                    "class" | "class_declaration" | "abstract_class_declaration"
                )
            {
                continue;
            }
            if n.kind() == "member_expression" && self.field_match(n, name, this_only) {
                let mut t = n;
                while let Some(p) = t.parent() {
                    if matches!(p.kind(), "parenthesized_expression" | "non_null_expression") {
                        t = p;
                    } else {
                        break;
                    }
                }
                if let Some(p) = t.parent() {
                    let is = |f: &str| p.child_by_field_name(f).map(|x| x.id()) == Some(t.id());
                    match p.kind() {
                        "assignment_expression" if is("left") => {
                            match p.child_by_field_name("right") {
                                Some(r) => sites.push(Site::Value(r)),
                                None => sites.push(Site::Unknown),
                            }
                        }
                        "augmented_assignment_expression" if is("left") => {
                            sites.push(Site::Unknown)
                        }
                        "for_in_statement" if is("left") => sites.push(Site::Unknown),
                        "update_expression" if is("argument") => sites.push(Site::Unknown),
                        k if k.ends_with("_pattern") => sites.push(Site::Unknown),
                        _ => {}
                    }
                }
            }
            let mut c = n.walk();
            stack.extend(n.children(&mut c));
        }
    }

    fn field_match(&self, n: Node, name: &str, this_only: bool) -> bool {
        if this_only {
            return this_field_name(n, self.src) == Some(name);
        }
        n.child_by_field_name("property").is_some_and(|p| {
            matches!(
                p.kind(),
                "property_identifier" | "private_property_identifier"
            ) && self.text(p) == name
        })
    }

    /// Constructor parameters with a modifier declare a field of that name.
    fn param_properties(
        &self,
        params: Node<'t>,
        name: &str,
        sites: &mut Vec<Site<'t>>,
        declared: &mut bool,
    ) {
        let mut c = params.walk();
        for p in params.named_children(&mut c) {
            if !matches!(p.kind(), "required_parameter" | "optional_parameter") {
                continue;
            }
            let mut k = p.walk();
            let modifier = p.children(&mut k).any(|x| {
                matches!(x.kind(), "accessibility_modifier" | "override_modifier")
                    || (!x.is_named() && x.kind() == "readonly")
            });
            let pat = p.child_by_field_name("pattern");
            if !modifier || !pat.is_some_and(|x| x.kind() == "identifier" && self.text(x) == name) {
                continue;
            }
            *declared = true;
            sites.push(match p.child_by_field_name("type") {
                Some(t) => Site::Type(t),
                None => Site::Unknown,
            });
        }
    }

    /// `ns.T` (TS/JS, Python) with `ns` an imported module: the class `T`
    /// itself (a static member). Anything else: unknown.
    fn namespaced(&self, n: Node, modules: &HashSet<&str>) -> Ty {
        let (o, p) = match self.fam {
            Fam::Ts => ("object", "property"),
            _ => ("object", "attribute"),
        };
        let (Some(obj), Some(prop)) = (n.child_by_field_name(o), n.child_by_field_name(p)) else {
            return Ty::Unknown;
        };
        let prop = self.text(prop);
        if modules.contains(self.text(obj)) && cap_words(prop) {
            Ty::Named(prop.to_string())
        } else {
            Ty::Unknown
        }
    }

    /// The types a type annotation allows (several for a union).
    fn type_ty(&self, n: Node) -> Vec<Ty> {
        let mut out = Vec::new();
        let mut stack = vec![n];
        while let Some(n) = stack.pop() {
            let t = self.text(n);
            let ty = match (self.fam, n.kind()) {
                (Fam::Ts, "type_annotation" | "parenthesized_type" | "readonly_type")
                | (Fam::Ts | Fam::Py, "union_type")
                | (Fam::Py, "type")
                | (Fam::Go, "pointer_type" | "parenthesized_type") => {
                    let mut c = n.walk();
                    stack.extend(n.named_children(&mut c));
                    continue;
                }
                (Fam::Py, "binary_operator")
                    if n.child_by_field_name("operator")
                        .is_some_and(|o| self.text(o) == "|") =>
                {
                    stack.extend(n.child_by_field_name("left"));
                    stack.extend(n.child_by_field_name("right"));
                    continue;
                }
                (Fam::Ts, "type_identifier") | (Fam::Go, "type_identifier") => self.named(t),
                (Fam::Py, "identifier") => match t {
                    "Any" | "object" | "Self" => Ty::Unknown,
                    _ => self.named(t),
                },
                (Fam::Py, "none") => Ty::Builtin,
                (Fam::Ts, "predefined_type") => match t {
                    "any" | "unknown" | "object" => Ty::Unknown,
                    _ => Ty::Builtin,
                },
                (Fam::Ts, "array_type" | "tuple_type" | "literal_type" | "function_type") => {
                    Ty::Builtin
                }
                (Fam::Ts, "generic_type") | (Fam::Go, "generic_type") => {
                    let field = if self.fam == Fam::Ts { "name" } else { "type" };
                    match n.child_by_field_name(field) {
                        Some(name) => {
                            stack.push(name);
                            // `Readonly<Cart>` has Cart's members.
                            if self.fam == Fam::Ts && !builtin_type(Fam::Ts, self.text(name)) {
                                if let Some(args) = n.child_by_field_name("type_arguments") {
                                    let mut c = args.walk();
                                    stack.extend(args.named_children(&mut c));
                                }
                            }
                            continue;
                        }
                        None => Ty::Unknown,
                    }
                }
                (Fam::Ts, "nested_type_identifier") | (Fam::Go, "qualified_type") => {
                    match n.child_by_field_name("name") {
                        Some(name) => Ty::Named(self.text(name).to_string()),
                        None => Ty::Unknown,
                    }
                }
                (Fam::Py, "attribute") => match n.child_by_field_name("attribute") {
                    Some(a) => match self.text(a) {
                        "Any" | "object" | "Self" => Ty::Unknown, // `typing.Any`
                        name => Ty::Named(name.to_string()),
                    },
                    None => Ty::Unknown,
                },
                // `list[Cart]`: the container; `Optional[Cart]` and the
                // like: unknown.
                (Fam::Py, "generic_type") => {
                    let mut c = n.walk();
                    let head = n
                        .named_children(&mut c)
                        .find(|c| c.kind() == "identifier")
                        .map(|c| self.text(c));
                    match head {
                        Some(h) if builtin_type(Fam::Py, h) => Ty::Named(h.to_string()),
                        _ => Ty::Unknown,
                    }
                }
                (
                    Fam::Go,
                    "slice_type"
                    | "array_type"
                    | "implicit_length_array_type"
                    | "map_type"
                    | "channel_type"
                    | "function_type",
                ) => Ty::Builtin,
                _ => Ty::Unknown,
            };
            out.push(ty);
        }
        if out.is_empty() {
            out.push(Ty::Unknown);
        }
        out
    }

    /// The type of a value expression, when it is plain.
    fn value_ty(&self, n: Node) -> Ty {
        let mut n = n;
        loop {
            match (self.fam, n.kind()) {
                (_, "parenthesized_expression")
                | (Fam::Ts, "non_null_expression" | "satisfies_expression") => {
                    match n.named_child(0) {
                        Some(inner) => n = inner,
                        None => return Ty::Unknown,
                    }
                }
                (Fam::Go, "unary_expression")
                    if n.child_by_field_name("operator")
                        .is_some_and(|o| self.text(o) == "&") =>
                {
                    match n.child_by_field_name("operand") {
                        Some(inner) => n = inner,
                        None => return Ty::Unknown,
                    }
                }
                _ => break,
            }
        }
        match (self.fam, n.kind()) {
            (Fam::Ts, "as_expression") => {
                let tys = n
                    .named_child(1)
                    .map(|t| self.type_ty(t))
                    .unwrap_or_default();
                match tys.as_slice() {
                    [one] => one.clone(),
                    _ => Ty::Unknown,
                }
            }
            (Fam::Ts, "new_expression") => match n.child_by_field_name("constructor") {
                Some(c) if c.kind() == "identifier" => self.named(self.text(c)),
                Some(c) if c.kind() == "member_expression" && self.is_module_path(c) => c
                    .child_by_field_name("property")
                    .map_or(Ty::Unknown, |p| Ty::Named(self.text(p).to_string())),
                _ => Ty::Unknown,
            },
            (
                Fam::Ts,
                "string"
                | "template_string"
                | "number"
                | "regex"
                | "array"
                | "object"
                | "true"
                | "false"
                | "null"
                | "arrow_function"
                | "function_expression"
                | "function",
            ) => Ty::Builtin,
            (Fam::Py, "call") => {
                let Some(f) = n.child_by_field_name("function") else {
                    return Ty::Unknown;
                };
                let name = match f.kind() {
                    "identifier" => self.text(f),
                    "attribute" if self.is_module_path(f) => f
                        .child_by_field_name("attribute")
                        .map_or("", |a| self.text(a)),
                    _ => "",
                };
                let held = f.kind() == "identifier" && self.aliases.contains(name);
                if !held && (self.classes.contains(name) || cap_words(name)) {
                    Ty::Named(name.to_string())
                } else {
                    Ty::Unknown
                }
            }
            (
                Fam::Py,
                "string"
                | "concatenated_string"
                | "integer"
                | "float"
                | "list"
                | "dictionary"
                | "set"
                | "tuple"
                | "list_comprehension"
                | "dictionary_comprehension"
                | "set_comprehension"
                | "generator_expression"
                | "true"
                | "false"
                | "none"
                | "lambda",
            ) => Ty::Builtin,
            (Fam::Go, "composite_literal") => match n.child_by_field_name("type") {
                Some(t) => match self.type_ty(t).as_slice() {
                    [one] => one.clone(),
                    _ => Ty::Unknown,
                },
                None => Ty::Unknown,
            },
            (Fam::Go, "call_expression")
                if n.child_by_field_name("function")
                    .is_some_and(|f| self.text(f) == "new") =>
            {
                let arg = n
                    .child_by_field_name("arguments")
                    .and_then(|a| a.named_child(0));
                match arg {
                    Some(a) if matches!(a.kind(), "identifier" | "type_identifier") => {
                        self.named(self.text(a))
                    }
                    Some(a) => match self.type_ty(a).as_slice() {
                        [one] => one.clone(),
                        _ => Ty::Unknown,
                    },
                    None => Ty::Unknown,
                }
            }
            (
                Fam::Go,
                "interpreted_string_literal"
                | "raw_string_literal"
                | "int_literal"
                | "float_literal"
                | "imaginary_literal"
                | "rune_literal"
                | "true"
                | "false"
                | "nil"
                | "func_literal",
            ) => Ty::Builtin,
            _ => Ty::Unknown,
        }
    }
}

/// `Cart`, `HttpClient`: a class name by convention (not `CONSTANT`).
fn cap_words(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().any(|c| c.is_ascii_lowercase())
}

/// `this` in a TS/JS class body (also inside arrow functions there): the
/// class. Inside a `function` or an object literal: unknown.
fn ts_this(node: Node, src: &str) -> Ty {
    ts_this_class(node)
        .and_then(|p| p.parent())
        .and_then(|c| c.child_by_field_name("name"))
        .and_then(|name| src.get(name.byte_range()))
        .map_or(Ty::Unknown, |s| Ty::Named(s.to_string()))
}

/// The `class_body` that `this` at `node` refers to, if any.
fn ts_this_class(node: Node) -> Option<Node> {
    let mut n = node.parent();
    while let Some(p) = n {
        match p.kind() {
            "class_body" => return Some(p),
            "function_declaration"
            | "function_expression"
            | "function"
            | "generator_function"
            | "generator_function_declaration"
            | "object"
            | "program" => return None,
            _ => n = p.parent(),
        }
    }
    None
}

/// `x` of `this.x` / `this.#x` (the receiver node `n`, a member expression).
fn this_field_name<'s>(n: Node, src: &'s str) -> Option<&'s str> {
    let obj = n.child_by_field_name("object")?;
    let prop = n.child_by_field_name("property")?;
    if unwrap(Fam::Ts, obj).kind() != "this"
        || !matches!(
            prop.kind(),
            "property_identifier" | "private_property_identifier"
        )
    {
        return None;
    }
    src.get(prop.byte_range())
}

/// `self`/`cls` as the first parameter of a method directly in a Python
/// class body: the class. `None` when it is not one (then it is read like
/// any other name).
fn py_self(node: Node, src: &str) -> Option<Ty> {
    let name = src.get(node.byte_range())?;
    let mut n = node.parent();
    let func = loop {
        let p = n?;
        match p.kind() {
            "function_definition" => break p,
            "class_definition" | "module" => return None,
            _ => n = p.parent(),
        }
    };
    let first = func.child_by_field_name("parameters")?.named_child(0)?;
    let first = match first.kind() {
        "identifier" => first,
        "typed_parameter" => first.named_child(0)?,
        _ => return None,
    };
    if src.get(first.byte_range())? != name {
        return None;
    }
    let mut up = func.parent()?;
    if up.kind() == "decorated_definition" {
        up = up.parent()?;
    }
    if up.kind() != "block" {
        return None;
    }
    let class = up.parent().filter(|c| c.kind() == "class_definition")?;
    let cname = class.child_by_field_name("name")?;
    Some(Ty::Named(src.get(cname.byte_range())?.to_string()))
}

/// Identifier-like nodes under `n` (and `n` itself), for patterns.
fn idents_under(n: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        if matches!(
            n.kind(),
            "identifier" | "shorthand_property_identifier_pattern"
        ) {
            out.push(n);
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    out
}

/// Whether `name`, bound by the TS/JS declarator `decl`, is a module or keeps
/// the name it was exported under: `const lib = require("m")`, `const { Cart }
/// = require("m")`, `const Cart = require("m").Cart`. A capitalised name for a
/// whole module (`const Basket = require("./cart")`) may be its one class.
fn keeps_name(decl: Node, name: Node, src: &str) -> bool {
    let text = |n: Node| src.get(n.byte_range()).unwrap_or_default();
    let is_name = decl.child_by_field_name("name").map(|n| n.id()) == Some(name.id());
    let Some(mut v) = decl.child_by_field_name("value") else {
        return false;
    };
    // A class expression without a heritage is its own type, and one with it
    // is in [`type_decls`].
    if v.kind() == "class" {
        return is_name;
    }
    let mut prop = None;
    loop {
        match v.kind() {
            "await_expression" | "parenthesized_expression" => match v.named_child(0) {
                Some(inner) => v = inner,
                None => return false,
            },
            "member_expression" if prop.is_none() => {
                prop = v.child_by_field_name("property");
                match v.child_by_field_name("object") {
                    Some(o) => v = o,
                    None => return false,
                }
            }
            "call_expression" => break,
            _ => return false,
        }
    }
    let required = v
        .child_by_field_name("function")
        .is_some_and(|f| matches!(text(f), "require" | "import"));
    required
        && match prop {
            Some(p) => is_name && text(p) == text(name),
            None if is_name => !text(name).starts_with(|c: char| c.is_ascii_uppercase()),
            None => name.kind() == "shorthand_property_identifier_pattern",
        }
}

/// Record the binding sites node `n` holds for the names in `need`, and
/// the type parameters, aliases and classes it declares.
fn binding_sites<'t>(
    fam: Fam,
    n: Node<'t>,
    src: &'t str,
    need: &HashSet<&str>,
    sites: &mut HashMap<&'t str, Vec<Site<'t>>>,
    reader: &mut Reader<'t>,
) {
    let text = |n: Node| -> &'t str { src.get(n.byte_range()).unwrap_or_default() };
    // Whether this node binds its names to a value, which in TS/JS and
    // Python may be any class: not a class definition or an import, nor the
    // names inside a pattern (the node around it counts).
    let holds = match fam {
        Fam::Ts => !matches!(
            n.kind(),
            "class_declaration"
                | "abstract_class_declaration"
                | "class"
                | "enum_declaration"
                | "internal_module"
                | "module"
                | "import_statement"
                | "shorthand_property_identifier_pattern"
                | "identifier"
        ),
        Fam::Py => !matches!(
            n.kind(),
            "class_definition"
                | "import_from_statement"
                | "global_statement"
                | "nonlocal_statement"
                | "identifier"
        ),
        Fam::Go => false,
    };
    let aliases = &mut reader.aliases;
    let rebound = &mut reader.rebound;
    let mut add = |name: Node<'t>, site: Site<'t>| {
        let t = text(name);
        if holds && !(n.kind() == "variable_declarator" && keeps_name(n, name, src)) {
            aliases.insert(t);
        }
        if fam == Fam::Py && n.kind() != "parameters" {
            rebound.insert(t);
        }
        if need.contains(t) {
            sites.entry(t).or_default().push(site);
        }
    };
    let unknown = Site::Unknown;
    let all_unknown = |n: Node<'t>, add: &mut dyn FnMut(Node<'t>, Site<'t>)| {
        for id in idents_under(n) {
            add(id, Site::Unknown);
        }
    };
    let field = |f: &str| n.child_by_field_name(f);
    match (fam, n.kind()) {
        // ---- TypeScript / JavaScript
        (Fam::Ts, "variable_declarator") => match field("name") {
            Some(name) if name.kind() == "identifier" => {
                let site = match (field("type"), field("value")) {
                    (Some(t), _) => Site::Type(t),
                    (None, Some(v)) => Site::Value(v),
                    (None, None) => unknown,
                };
                add(name, site);
            }
            Some(p) => all_unknown(p, &mut add),
            None => {}
        },
        (Fam::Ts, "required_parameter" | "optional_parameter") => {
            if let Some(p) = field("pattern").or_else(|| field("name")) {
                match (p.kind(), field("type")) {
                    ("this", _) => {}
                    ("identifier", Some(t)) => add(p, Site::Type(t)),
                    _ => all_unknown(p, &mut add),
                }
            }
        }
        (Fam::Ts, "formal_parameters") => {
            // JavaScript: bare parameters and patterns.
            let mut c = n.walk();
            for p in n.named_children(&mut c) {
                if !matches!(p.kind(), "required_parameter" | "optional_parameter") {
                    all_unknown(p, &mut add);
                }
            }
        }
        (Fam::Ts, "arrow_function") => {
            if let Some(p) = field("parameter") {
                add(p, unknown);
            }
        }
        (Fam::Ts, "for_in_statement") => {
            if let Some(l) = field("left") {
                all_unknown(l, &mut add);
            }
        }
        (Fam::Ts, "catch_clause") => {
            if let Some(p) = field("parameter") {
                all_unknown(p, &mut add);
            }
        }
        (Fam::Ts, "assignment_expression") => match field("left") {
            Some(l) if l.kind() == "identifier" => match field("right") {
                Some(r) => add(l, Site::Value(r)),
                None => add(l, unknown),
            },
            Some(l) if l.kind().ends_with("pattern") => all_unknown(l, &mut add),
            _ => {}
        },
        (Fam::Ts, "augmented_assignment_expression") => {
            if let Some(l) = field("left").filter(|l| l.kind() == "identifier") {
                add(l, unknown);
            }
        }
        (Fam::Ts, "class_declaration" | "abstract_class_declaration" | "class") => {
            if let Some(name) = field("name") {
                add(name, Site::Class(text(name)));
            }
        }
        (
            Fam::Ts,
            "function_declaration"
            | "generator_function_declaration"
            | "function_expression"
            | "function"
            | "generator_function"
            | "enum_declaration"
            | "internal_module"
            | "module",
        ) => {
            if let Some(name) = field("name") {
                add(name, unknown);
            }
        }
        (Fam::Ts, "import_statement") => {
            // Module bindings come from the caller; other imported names
            // are values of any type.
            let mut c = n.walk();
            for clause in n
                .named_children(&mut c)
                .filter(|c| c.kind() == "import_clause")
            {
                for id in idents_under(clause) {
                    let inside_ns = id.parent().is_some_and(|p| p.kind() == "namespace_import");
                    if !inside_ns {
                        add(id, unknown);
                    }
                }
            }
        }
        (Fam::Ts, "import_alias") => {
            // `import Basket = ns.Cart`
            if let Some(name) = n.named_child(0) {
                add(name, unknown);
            }
        }
        (Fam::Ts, "type_parameter") => {
            if let Some(name) = field("name") {
                reader.type_params.insert(text(name));
            }
        }
        (Fam::Ts, "type_alias_declaration") => {
            if let Some(name) = field("name") {
                reader.aliases.insert(text(name));
            }
        }
        (Fam::Ts, "shorthand_property_identifier_pattern") => add(n, unknown),
        (Fam::Ts, _)
            if n.kind() == "identifier"
                && n.parent().is_some_and(|p| {
                    matches!(
                        p.kind(),
                        "object_pattern"
                            | "array_pattern"
                            | "rest_pattern"
                            | "pair_pattern"
                            | "assignment_pattern"
                            | "object_assignment_pattern"
                    )
                }) =>
        {
            add(n, unknown);
        }

        // ---- Python
        (Fam::Py, "assignment") => {
            let Some(l) = field("left") else { return };
            if l.kind() == "identifier" {
                let site = match (field("type"), field("right")) {
                    (Some(t), _) => Site::Type(t),
                    (None, Some(r)) => Site::Value(r),
                    (None, None) => unknown,
                };
                add(l, site);
            } else if matches!(l.kind(), "pattern_list" | "tuple_pattern" | "list_pattern") {
                all_unknown(l, &mut add);
            }
        }
        (Fam::Py, "type_alias_statement") => {
            for id in field("left").map(idents_under).unwrap_or_default() {
                add(id, unknown);
            }
        }
        (Fam::Py, "augmented_assignment") => {
            if let Some(l) = field("left").filter(|l| l.kind() == "identifier") {
                add(l, unknown);
            }
        }
        (Fam::Py, "named_expression") => {
            if let (Some(name), Some(v)) = (field("name"), field("value")) {
                add(name, Site::Value(v));
            }
        }
        (Fam::Py, "for_statement" | "for_in_clause") => {
            if let Some(l) = field("left") {
                all_unknown(l, &mut add);
            }
        }
        (Fam::Py, "as_pattern") => {
            if let Some(a) = field("alias") {
                all_unknown(a, &mut add);
            }
        }
        (Fam::Py, "except_clause") => {
            if let Some(a) = field("alias") {
                all_unknown(a, &mut add);
            }
        }
        (Fam::Py, "parameters" | "lambda_parameters") => {
            let mut c = n.walk();
            for p in n.named_children(&mut c) {
                match p.kind() {
                    "identifier" => add(p, unknown),
                    "typed_parameter" => {
                        let t = p.child_by_field_name("type");
                        let mut c2 = p.walk();
                        for id in p.named_children(&mut c2) {
                            match (id.kind(), t) {
                                ("identifier", Some(t)) => add(id, Site::Type(t)),
                                ("type", _) => {}
                                _ => all_unknown(id, &mut add),
                            }
                        }
                    }
                    "typed_default_parameter" => {
                        if let Some(name) = p.child_by_field_name("name") {
                            match p.child_by_field_name("type") {
                                Some(t) => add(name, Site::Type(t)),
                                None => add(name, unknown),
                            }
                        }
                    }
                    "default_parameter" => {
                        if let Some(name) = p.child_by_field_name("name") {
                            all_unknown(name, &mut add);
                        }
                    }
                    _ => all_unknown(p, &mut add),
                }
            }
        }
        (Fam::Py, "class_definition") => {
            if let Some(name) = field("name") {
                reader.classes.insert(text(name));
                add(name, Site::Class(text(name)));
            }
        }
        (Fam::Py, "function_definition") => {
            if let Some(name) = field("name") {
                add(name, unknown);
            }
        }
        (Fam::Py, "global_statement" | "nonlocal_statement" | "case_pattern") => {
            all_unknown(n, &mut add);
        }
        (Fam::Py, "import_from_statement") => {
            let mut c = n.walk();
            for name in n.children_by_field_name("name", &mut c) {
                let local = match name.kind() {
                    "aliased_import" => name.child_by_field_name("alias"),
                    _ => Some(name),
                };
                if let Some(l) = local {
                    add(l, unknown);
                }
            }
        }
        (Fam::Py, "type_parameter") => {
            for id in idents_under(n) {
                reader.type_params.insert(text(id));
            }
        }
        (Fam::Py, "identifier")
            if n.parent().is_some_and(|p| {
                matches!(
                    p.kind(),
                    "pattern_list"
                        | "tuple_pattern"
                        | "list_pattern"
                        | "list_splat_pattern"
                        | "dictionary_splat_pattern"
                        | "as_pattern_target"
                        | "splat_pattern"
                )
            }) =>
        {
            add(n, unknown);
        }

        // ---- Go
        (Fam::Go, "var_spec" | "const_spec") => {
            let mut c = n.walk();
            let names: Vec<Node> = n.children_by_field_name("name", &mut c).collect();
            let values: Vec<Node> = field("value")
                .map(|v| {
                    let mut c = v.walk();
                    v.named_children(&mut c).collect()
                })
                .unwrap_or_default();
            for (i, name) in names.iter().enumerate() {
                let site = match (field("type"), values.get(i)) {
                    (Some(t), _) => Site::Type(t),
                    (None, Some(v)) if values.len() == names.len() => Site::Value(*v),
                    _ => unknown,
                };
                add(*name, site);
            }
        }
        (Fam::Go, "short_var_declaration" | "assignment_statement") => {
            let list = |f: &str| -> Vec<Node<'t>> {
                n.child_by_field_name(f)
                    .map(|l| {
                        let mut c = l.walk();
                        l.named_children(&mut c).collect()
                    })
                    .unwrap_or_default()
            };
            let plain = n.kind() == "short_var_declaration"
                || n.child_by_field_name("operator")
                    .is_some_and(|o| text(o) == "=");
            let (left, right) = (list("left"), list("right"));
            for (i, l) in left.iter().enumerate() {
                if l.kind() != "identifier" {
                    continue;
                }
                match right.get(i) {
                    Some(r) if plain && left.len() == right.len() => add(*l, Site::Value(*r)),
                    _ => add(*l, unknown),
                }
            }
        }
        (Fam::Go, "parameter_declaration") => {
            let t = field("type");
            let mut c = n.walk();
            for name in n.children_by_field_name("name", &mut c) {
                match t {
                    Some(t) => add(name, Site::Type(t)),
                    None => add(name, unknown),
                }
            }
        }
        (Fam::Go, "variadic_parameter_declaration") => {
            if let Some(name) = field("name") {
                add(name, unknown);
            }
        }
        (Fam::Go, "range_clause" | "receive_statement") => {
            if let Some(l) = field("left") {
                all_unknown(l, &mut add);
            }
        }
        (Fam::Go, "type_switch_statement") => {
            if let Some(a) = field("alias") {
                all_unknown(a, &mut add);
            }
        }
        (Fam::Go, "function_declaration") => {
            if let Some(name) = field("name") {
                add(name, unknown);
            }
        }
        (Fam::Go, "type_spec") => {
            if let Some(name) = field("name") {
                add(name, Site::Class(text(name)));
            }
        }
        (Fam::Go, "type_alias") => {
            if let Some(name) = field("name") {
                add(name, unknown);
                reader.aliases.insert(text(name));
            }
        }
        (Fam::Go, "method_declaration") => {
            // `func (b *Box[U]) ..` names the type parameters of `Box`.
            let mut stack: Vec<Node> = field("receiver").into_iter().collect();
            while let Some(n) = stack.pop() {
                let args = n.kind() == "type_arguments";
                let mut c = n.walk();
                for x in n.named_children(&mut c) {
                    if args {
                        reader.type_params.insert(text(x));
                    } else {
                        stack.push(x);
                    }
                }
            }
        }
        (Fam::Go, "type_parameter_declaration") => {
            let mut c = n.walk();
            for name in n.children_by_field_name("name", &mut c) {
                reader.type_params.insert(text(name));
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Type hierarchy.

/// The class names a value or type on the right of `Name = ..` may stand
/// for: `Cart`, `mixin(Cart)`, `class extends Cart {}`, `Union[Cart, None]`.
/// Not what a function, an object or a list there merely mentions (that
/// would relate every component of an app to every other).
fn alias_of(right: Node, src: &str, out: &mut Vec<String>) {
    let mut stack = vec![right];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "identifier" | "type_identifier" | "property_identifier" => {
                let t = src.get(n.byte_range()).unwrap_or_default();
                if t.starts_with(|c: char| c.is_ascii_uppercase()) {
                    out.push(t.to_string());
                }
            }
            "arrow_function"
            | "function_expression"
            | "function"
            | "generator_function"
            | "class_body"
            | "object"
            | "array"
            | "new_expression"
            | "jsx_element"
            | "jsx_self_closing_element"
            | "template_string"
            | "lambda"
            | "dictionary"
            | "list"
            | "set"
            | "tuple"
            | "string"
            | "list_comprehension"
            | "dictionary_comprehension"
            | "set_comprehension"
            | "generator_expression" => {}
            _ => {
                let mut c = n.walk();
                stack.extend(n.named_children(&mut c));
            }
        }
    }
}

/// The types one file declares, each with the names it extends, embeds or
/// implements (every name in its heritage, so a mixin call or a generic
/// argument counts too: more relations only keep more uses). Another name for
/// a class (`import { Cart as Basket }`, `const Basket = Cart`) counts as a
/// subtype of it.
pub(super) fn type_decls(fam: Fam, root: Node, src: &str) -> Vec<(String, Vec<String>)> {
    let text = |n: Node| src.get(n.byte_range()).unwrap_or_default().to_string();
    let names_under = |n: Node, out: &mut Vec<String>| {
        let mut stack = vec![n];
        while let Some(n) = stack.pop() {
            if matches!(
                n.kind(),
                "identifier" | "type_identifier" | "property_identifier"
            ) {
                out.push(text(n));
            }
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
        }
    };
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
        let mut bases = Vec::new();
        // Other names for a class. The nodes of a renaming import also have
        // a `name`: the original one.
        let renamed = match (fam, n.kind()) {
            (Fam::Ts, "import_specifier" | "export_specifier") | (Fam::Py, "aliased_import") => {
                n.child_by_field_name("alias").map(|a| (a, "name"))
            }
            (Fam::Ts, "variable_declarator") => n
                .child_by_field_name("name")
                .filter(|x| x.kind() == "identifier")
                .map(|x| (x, "value")),
            (Fam::Py, "assignment") => n
                .child_by_field_name("left")
                .filter(|x| x.kind() == "identifier")
                .map(|x| (x, "right")),
            // `type Basket[T] = ..`: the first name on the left.
            (Fam::Py, "type_alias_statement") => {
                let mut x = n.child_by_field_name("left");
                while let Some(y) = x.filter(|y| y.kind() != "identifier") {
                    x = y.named_child(0);
                }
                x.map(|x| (x, "right"))
            }
            _ => None,
        };
        if let Some((alias, of)) = renamed {
            let alias = text(alias);
            if alias.starts_with(|c: char| c.is_ascii_uppercase()) {
                if let Some(v) = n.child_by_field_name(of) {
                    alias_of(v, src, &mut bases);
                }
                if !bases.is_empty() {
                    out.push((alias, bases));
                }
            }
            continue;
        }
        let Some(name) = n.child_by_field_name("name") else {
            continue;
        };
        match (fam, n.kind()) {
            (
                Fam::Ts,
                "class_declaration"
                | "abstract_class_declaration"
                | "class"
                | "interface_declaration",
            ) => {
                let mut c = n.walk();
                for h in n
                    .named_children(&mut c)
                    .filter(|h| matches!(h.kind(), "class_heritage" | "extends_type_clause"))
                {
                    names_under(h, &mut bases);
                }
            }
            (Fam::Ts, "type_alias_declaration") => {
                if let Some(v) = n.child_by_field_name("value") {
                    names_under(v, &mut bases);
                }
            }
            (Fam::Py, "class_definition") => {
                if let Some(s) = n.child_by_field_name("superclasses") {
                    names_under(s, &mut bases);
                }
            }
            (Fam::Go, "type_spec" | "type_alias") => {
                let Some(t) = n.child_by_field_name("type") else {
                    continue;
                };
                match t.kind() {
                    // Only embedded fields promote methods.
                    "struct_type" => {
                        let mut s = vec![t];
                        while let Some(x) = s.pop() {
                            if x.kind() == "field_declaration" {
                                if x.child_by_field_name("name").is_none() {
                                    if let Some(ft) = x.child_by_field_name("type") {
                                        names_under(ft, &mut bases);
                                    }
                                }
                                continue;
                            }
                            let mut c = x.walk();
                            s.extend(x.named_children(&mut c));
                        }
                    }
                    _ => names_under(t, &mut bases),
                }
            }
            _ => continue,
        }
        out.push((text(name), bases));
    }
    out
}

/// The names related to `owner` through `decls`: its subtypes (any depth)
/// and its supertypes (any depth), with `owner` itself.
pub(super) fn related_names(owner: &str, decls: &[(String, Vec<String>)]) -> HashSet<String> {
    let mut subs: HashSet<String> = HashSet::from([owner.to_string()]);
    loop {
        let before = subs.len();
        for (name, bases) in decls {
            if !subs.contains(name) && bases.iter().any(|b| subs.contains(b)) {
                subs.insert(name.clone());
            }
        }
        if subs.len() == before {
            break;
        }
    }
    let mut supers: HashSet<String> = HashSet::from([owner.to_string()]);
    loop {
        let before = supers.len();
        for (name, bases) in decls {
            if supers.contains(name) {
                supers.extend(bases.iter().cloned());
            }
        }
        if supers.len() == before {
            break;
        }
    }
    subs.extend(supers);
    subs
}
