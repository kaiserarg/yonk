//! Part of [`FindingKind::ArityMismatch`]: one side changes the type of a
//! parameter of a Java method or constructor (`int n` to `String n`), and the
//! other adds a call with a literal only the old type takes (`K.f(1)`). Git
//! merges this cleanly, but the result does not compile (`incompatible types:
//! int cannot be converted to String`).
//!
//! # What counts
//!
//! A method `m` of a top-level class or interface `K`, the only `m` there in
//! every version, or the only constructor of such a class. One side changed the
//! type of a parameter but not how many there are, and the merge kept that. A
//! call counts when it has as many arguments and is one of:
//!
//! - `k.m(..)` or `this.k.m(..)`, where `k` is a parameter, local, `for`
//!   variable or own field written with the type `K`;
//! - `K.m(..)`, where `m` is static and no variable `K` may be in scope;
//! - `new K(..).m(..)`, where `K` is a class that is not abstract;
//! - a bare `m(..)` right in a method or constructor of `K`, not in a type
//!   inside it, and for an instance method not from a static context;
//! - `new K(..)` itself, for the constructor of a class that is not abstract.
//!   This one also counts as the value of a field or anywhere inside that
//!   value: an argument of another call, a lambda, an array.
//!
//! An argument is wrong when it is a literal, also in parentheses or with a sign,
//! that the old type takes and the new one can't (see [`takes`]). The types
//! known are the primitive ones, their boxes, `String`, `Object`, `Number` and
//! `CharSequence`. A file is reported, once for each method, when a caller in it
//! has more such calls on the other side than in base, and one in the merge.
//!
//! # What is left out
//!
//! Widening (`int` to `long`), boxing, `Object`, `Number` and `null` for a
//! reference type are right in Java, so they are no finding.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: a varargs method; any other method of that name, also one that a
//! supertype or Lombok may add; any other type of a parameter, such as a type
//! parameter; a `String` that may not be the one of `java.lang` (declared in the
//! merge or in a file `String.java`, a type parameter, or imported from
//! elsewhere); a class `K` that may be another one, or that the caller can't
//! access; `K` or `String` when a file that can't be parsed may declare it; and
//! a caller in a type with a supertype not seen, whose member types are in
//! scope. Nothing is reported when the side that changed the type has a wrong
//! call itself: it was broken before the merge.
//!
//! A type in another file is found as in the `override_java` module. Two files
//! without a package see each other when they are in the same directory.
//!
//! # Known misses
//!
//! - a method with an overload, even of another number of parameters;
//! - a method with parameters of a class that extends or implements anything;
//! - methods and constructors of nested classes, records and enums;
//! - a call through an inherited method, a static import, a chain
//!   (`a.b().m(1)`) or a qualified name (`p.K.m(1)`);
//! - a method call in a field initializer (`int a = K.m(1);`);
//! - any call in an initializer block, in the arguments of an enum constant, or
//!   in an anonymous or local class, and `this(..)` and `super(..)`;
//! - an argument that is no literal: a variable, a cast, `1 + 2`;
//! - other types, such as an enum, a `List` or an array.
//!
//! # Cost
//!
//! Nothing but a look at the headers of the changed entities, unless a side
//! changed the type of a parameter to one that refuses a literal the old type
//! takes, and the other changed a Java file that has the method's name. Then one
//! walk of each Java file of the merged text, and of the input versions only when
//! the merged text has a wrong call.

use super::paths_rust::{children, text};
use super::{
    mentions, FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The types of `java.lang` that [`takes`] knows.
const KNOWN: &[&str] = &[
    "Boolean",
    "Byte",
    "CharSequence",
    "Character",
    "Double",
    "Float",
    "Integer",
    "Long",
    "Number",
    "Object",
    "Short",
    "String",
];

const PRIMITIVES: &[&str] = &[
    "boolean", "byte", "char", "double", "float", "int", "long", "short",
];

/// JDK types without member types: package, name.
const PLAIN: &[(&str, &str)] = &[
    ("java.lang", "Object"),
    ("java.lang", "Runnable"),
    ("java.lang", "Comparable"),
    ("java.lang", "Cloneable"),
    ("java.lang", "AutoCloseable"),
    ("java.lang", "Iterable"),
    ("java.io", "Serializable"),
    ("java.io", "Closeable"),
    ("java.util.concurrent", "Callable"),
];

/// Lombok annotations that generate constructors, as in `visibility_java`.
const LOMBOK_CONSTRUCTORS: &[&str] = &[
    "Data",
    "Value",
    "Builder",
    "SuperBuilder",
    "AllArgsConstructor",
    "RequiredArgsConstructor",
    "NoArgsConstructor",
    "StandardException",
];

/// The type of a literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lit {
    Int,
    Long,
    Float,
    Double,
    Char,
    Bool,
    Str,
    Null,
}

impl Lit {
    const ALL: [Lit; 8] = [
        Lit::Int,
        Lit::Long,
        Lit::Float,
        Lit::Double,
        Lit::Char,
        Lit::Bool,
        Lit::Str,
        Lit::Null,
    ];

    /// The literal `node`, also in parentheses or with a sign; `None` for any
    /// other expression.
    fn read(node: Node, src: &str) -> Option<Lit> {
        let mut node = node;
        let mut signed = false;
        loop {
            node = match node.kind() {
                "parenthesized_expression" => children(node).into_iter().find(Node::is_named)?,
                "unary_expression" => {
                    let sign = node.child_by_field_name("operator")?.kind();
                    matches!(sign, "+" | "-").then_some(())?;
                    signed = true;
                    node.child_by_field_name("operand")?
                }
                _ => break,
            };
        }
        let ends = |suffix: [char; 2]| Some(text(node, src)?.ends_with(suffix));
        let lit = match node.kind() {
            "decimal_integer_literal"
            | "hex_integer_literal"
            | "octal_integer_literal"
            | "binary_integer_literal" => match ends(['l', 'L'])? {
                true => Lit::Long,
                false => Lit::Int,
            },
            "decimal_floating_point_literal" | "hex_floating_point_literal" => {
                match ends(['f', 'F'])? {
                    true => Lit::Float,
                    false => Lit::Double,
                }
            }
            // A sign makes these an `int`, or an error.
            _ if signed => return None,
            "character_literal" => Lit::Char,
            "true" | "false" => Lit::Bool,
            "string_literal" => {
                let parts = children(node);
                let plain = parts.iter().all(|c| c.kind() != "string_interpolation");
                plain.then_some(Lit::Str)?
            }
            "null_literal" => Lit::Null,
            _ => return None,
        };
        Some(lit)
    }

    /// As the message names it.
    fn describe(self) -> &'static str {
        match self {
            Lit::Int => "an `int` literal",
            Lit::Long => "a `long` literal",
            Lit::Float => "a `float` literal",
            Lit::Double => "a `double` literal",
            Lit::Char => "a `char` literal",
            Lit::Bool => "a `boolean` literal",
            Lit::Str => "a `String` literal",
            Lit::Null => "`null`",
        }
    }
}

/// Whether a parameter of the primitive or `java.lang` type `ty` takes the
/// literal in a call, where a constant is not narrowed: `f(1)` is an error for
/// a `byte`. `None` if not known.
fn takes(ty: &str, lit: Lit) -> Option<bool> {
    use Lit::*;
    Some(match ty {
        "boolean" => lit == Bool,
        "char" => lit == Char,
        "byte" | "short" => false,
        "int" => matches!(lit, Char | Int),
        "long" => matches!(lit, Char | Int | Long),
        "float" => matches!(lit, Char | Int | Long | Float),
        "double" => matches!(lit, Char | Int | Long | Float | Double),
        "Boolean" => matches!(lit, Bool | Null),
        "Character" => matches!(lit, Char | Null),
        "Integer" => matches!(lit, Int | Null),
        "Long" => matches!(lit, Long | Null),
        "Float" => matches!(lit, Float | Null),
        "Double" => matches!(lit, Double | Null),
        "Byte" | "Short" => lit == Null,
        "String" => matches!(lit, Str | Null),
        "Object" => true,
        "Number" if matches!(lit, Int | Long | Float | Double | Null) => true,
        "CharSequence" if matches!(lit, Str | Null) => true,
        _ => return None,
    })
}

/// Whether a parameter that was an `old` and is a `new` no longer takes `lit`.
fn refuses(old: &str, new: &str, lit: Lit) -> bool {
    takes(old, lit) == Some(true) && takes(new, lit) == Some(false)
}

/// The type without the package `java.lang`.
fn simple(ty: &str) -> &str {
    ty.strip_prefix("java.lang.").unwrap_or(ty)
}

/// A method or constructor one side gave other parameter types.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate<'f> {
    file: usize,
    class: &'f str,
    /// The name of the class for a constructor.
    method: &'f str,
    /// The side that changed it.
    side: MergeSide,
    /// The types of all parameters, as [`type_text`] writes them.
    old: Vec<String>,
    new: Vec<String>,
}

/// A caller: the file, its type with the types around it, its name; that of a
/// field ends in ` =`, as a method may have the same one.
type Caller = (usize, String, String);

/// A call with an argument the new type refuses: its caller, the index of the
/// parameter, and the literal.
type Wrong = (Caller, usize, Lit);

/// The old and new type of each parameter, without a package. `None` for one
/// that is not surely a type [`takes`] knows.
type Types<'c> = Vec<(Option<&'c str>, Option<&'c str>)>;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(
    files: &[FileAnalysis],
    opaque: &[&str],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let candidates = candidates(&files);
    if candidates.is_empty() {
        return;
    }
    let names: HashSet<&str> = candidates.iter().map(|c| c.method).collect();
    let version = |v: usize| Version::new(&files, opaque, &names, v);
    let Some(merged) = version(MERGED) else {
        return;
    };
    let mut wrong: Vec<(&Candidate, bool, Vec<Wrong>)> = Vec::new();
    for c in &candidates {
        let Some(target) = merged.target(c, &c.new) else {
            continue;
        };
        let types = c.types(&[(&merged, &target)]);
        let calls = merged.wrong_calls(&target, &types);
        if !calls.is_empty() {
            wrong.push((c, target.method.is_constructor, calls));
        }
    }
    if wrong.is_empty() {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (version(BASE), version(OURS), version(THEIRS))
    else {
        return;
    };
    for (c, is_constructor, calls) in wrong {
        let versions = match c.side {
            MergeSide::Ours => [&base, &ours, &theirs, &merged],
            MergeSide::Theirs => [&base, &theirs, &ours, &merged],
        };
        let found = broken(c, calls, versions).unwrap_or_default();
        for (file, (at, lit)) in found {
            let (Some(old), Some(new)) = (c.old.get(at), c.new.get(at)) else {
                continue;
            };
            if repo.is_some_and(|repo| may_hide(repo, [old, new])) {
                continue;
            }
            let what = if is_constructor {
                format!("the constructor of `{}`", c.class)
            } else {
                format!("`{}.{}`", c.class, c.method)
            };
            out.push(Finding {
                path: files.get(file).and_then(|f| f.path).map(str::to_string),
                kind: FindingKind::ArityMismatch,
                symbol: c.method.to_string(),
                side: Some(c.side),
                message: format!(
                    "{} changed parameter {} of {what} from `{old}` to `{new}`, but {} added a \
                     call that passes {}",
                    c.side.name(),
                    at + 1,
                    c.side.other().name(),
                    lit.describe(),
                ),
            });
        }
    }
}

/// Whether a file the merge did not change may declare one of the types: a
/// class of the same package hides one of `java.lang`.
fn may_hide(repo: &dyn RepoFiles, types: [&String; 2]) -> bool {
    let names: Vec<String> = types
        .iter()
        .filter(|ty| KNOWN.contains(&ty.as_str()))
        .map(|ty| format!("{ty}.java"))
        .collect();
    let found = || repo.files_named(&names);
    !names.is_empty() && found().is_some_and(|paths| !paths.is_empty())
}

/// The files where the other side added a wrong call of the candidate, with the
/// first one's parameter and literal. `calls` holds those of the merged text;
/// the versions are base, the side that changed the types, the other side and
/// the merge. `None` when unclear, or when it was broken before the merge.
fn broken(
    c: &Candidate,
    calls: Vec<Wrong>,
    [base, changing, calling, merged]: [&Version; 4],
) -> Option<BTreeMap<usize, (usize, Lit)>> {
    let in_base = base.target(c, &c.old)?;
    let in_changing = changing.target(c, &c.new)?;
    let in_calling = calling.target(c, &c.old)?;
    let in_merged = merged.target(c, &c.new)?;
    let is_constructor = in_merged.method.is_constructor;
    let others = [&in_base, &in_changing, &in_calling];
    if others
        .iter()
        .any(|t| t.method.is_constructor != is_constructor)
    {
        return None;
    }
    let types = c.types(&[
        (base, &in_base),
        (changing, &in_changing),
        (calling, &in_calling),
        (merged, &in_merged),
    ]);
    if !changing.wrong_calls(&in_changing, &types).is_empty() {
        return None;
    }
    let before = base.wrong_calls(&in_base, &types);
    let added = calling.wrong_calls(&in_calling, &types);
    let mut out = BTreeMap::new();
    for (caller, at, lit) in calls {
        let count = |calls: &[Wrong]| calls.iter().filter(|(by, ..)| *by == caller).count();
        // A type may be clear in the merge alone.
        let known = types.get(at).is_some_and(|(old, new)| {
            let types = old.zip(*new);
            types.is_some_and(|(old, new)| refuses(old, new, lit))
        });
        if known && count(&added) > count(&before) {
            out.entry(caller.0).or_insert((at, lit));
        }
    }
    Some(out)
}

impl Candidate<'_> {
    /// The types of the parameters, as far as they are clear in all `versions`.
    fn types(&self, versions: &[(&Version, &Target)]) -> Types<'_> {
        let clear = |ty: &str| versions.iter().all(|(v, target)| v.knows(target, ty));
        let types = self.old.iter().zip(&self.new);
        types
            .map(|(old, new)| {
                (
                    clear(old).then_some(simple(old)),
                    clear(new).then_some(simple(new)),
                )
            })
            .collect()
    }
}

/// The methods and constructors with a parameter whose type one side changed
/// so that it refuses a literal, when the other side left the types alone and
/// changed a file that has the name. Reads no tree.
fn candidates<'f>(files: &[&'f FileAnalysis]) -> Vec<Candidate<'f>> {
    let mut out = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (s, o) = (side.version(), side.other().version());
        let texts: Vec<&str> = files
            .iter()
            .filter(|f| f.src[o] != f.src[BASE])
            .map(|f| f.src[o])
            .collect();
        if texts.is_empty() {
            continue;
        }
        for (file, f) in files.iter().enumerate() {
            if f.src[s] == f.src[BASE] {
                continue;
            }
            let of = |v: usize| -> HashMap<&'f str, &'f str> {
                let src = f.src[v];
                f.entities[v]
                    .iter()
                    .filter_map(|e| Some((e.name.as_str(), src.get(e.span.clone())?)))
                    .collect()
            };
            let (base, other) = (of(BASE), of(o));
            for e in f.entities[s].iter() {
                let name = e.name.as_str();
                let Some((class, method)) = name.split_once('.') else {
                    continue;
                };
                // Of a nested type, or an overload.
                if method.contains(['.', '#']) || f.defs.iter().any(|d| d.get(name) != Some(&1)) {
                    continue;
                }
                let (Some(now), Some(&was), Some(&kept)) = (
                    f.src[s].get(e.span.clone()),
                    base.get(name),
                    other.get(name),
                ) else {
                    continue;
                };
                if now == was {
                    continue;
                }
                let types = |text| param_types(text, method);
                let (Some(new), Some(old)) = (types(now), types(was)) else {
                    continue;
                };
                let refused = old.len() == new.len()
                    && old.iter().zip(&new).any(|(old, new)| {
                        old != new
                            && Lit::ALL
                                .iter()
                                .any(|lit| refuses(simple(old), simple(new), *lit))
                    });
                if refused
                    && types(kept).as_ref() == Some(&old)
                    && texts.iter().any(|text| mentions(text, method))
                {
                    out.push(Candidate {
                        file,
                        class,
                        method,
                        side,
                        old,
                        new,
                    });
                }
            }
        }
    }
    out
}

/// The words, literals and other characters of a Java text, without spaces and
/// comments.
struct Tokens<'a>(&'a str);

impl<'a> Iterator for Tokens<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        loop {
            let rest = self.0.trim_start();
            let c = rest.chars().next()?;
            let comment = if rest.starts_with("//") {
                Some(rest.find('\n').unwrap_or(rest.len()))
            } else {
                let body = rest.strip_prefix("/*");
                body.map(|body| body.find("*/").map_or(rest.len(), |i| i + 4))
            };
            if let Some(len) = comment {
                self.0 = rest.get(len..)?;
                continue;
            }
            let len = if let Some(body) = rest.strip_prefix("\"\"\"") {
                body.find("\"\"\"").map_or(rest.len(), |i| i + 6)
            } else if matches!(c, '"' | '\'') {
                quoted(rest, c)
            } else if is_word(c) {
                rest.find(|c| !is_word(c)).unwrap_or(rest.len())
            } else if rest.starts_with("...") {
                3
            } else {
                c.len_utf8()
            };
            let (token, after) = (rest.get(..len)?, rest.get(len..)?);
            self.0 = after;
            return Some(token);
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

/// The length of the literal `text` starts with, up to and with its closing
/// `quote`.
fn quoted(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        if !escaped && c == quote {
            return i + c.len_utf8();
        }
        escaped = !escaped && c == '\\';
    }
    text.len()
}

/// The types of the parameters of the method or constructor `name` that `text`
/// declares, as [`type_text`] writes them. `None` for a varargs parameter and
/// other forms not read. Only a first look: the syntax trees decide.
fn param_types(text: &str, name: &str) -> Option<Vec<String>> {
    let mut tokens = Tokens(text);
    let (mut before, mut last) = ("", "");
    let mut depth = 0usize;
    loop {
        let token = tokens.next()?;
        match token {
            // Not an annotation `@name(..)`.
            "(" if depth == 0 && last == name && !matches!(before, "@" | ".") => break,
            "(" => depth += 1,
            ")" => depth = depth.saturating_sub(1),
            // The body, or the value of a field.
            "{" | "=" | ";" if depth == 0 => return None,
            _ => {}
        }
        (before, last) = (last, token);
    }
    let mut out = Vec::new();
    let mut param: Vec<&str> = Vec::new();
    loop {
        let token = tokens.next()?;
        if depth == 0 && matches!(token, "," | ")") {
            if !param.is_empty() {
                // The name comes last.
                let name = param.pop()?;
                let ty = type_text(param.drain(..));
                if ty.is_empty() || ty.contains("...") || !name.starts_with(is_word) {
                    return None;
                }
                out.push(ty);
            }
            if token == ")" {
                return Some(out);
            }
            continue;
        }
        match token {
            "(" | "[" | "{" | "<" => depth += 1,
            ")" | "]" | "}" | ">" => depth = depth.checked_sub(1)?,
            _ => {}
        }
        param.push(token);
    }
}

/// The type these tokens write, without annotations, `final` and spaces that
/// are not needed.
fn type_text<'a>(tokens: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    let mut tokens = tokens.peekable();
    while let Some(token) = tokens.next() {
        if token == "@" {
            tokens.next();
            while tokens.next_if_eq(&".").is_some() {
                tokens.next();
            }
            if tokens.next_if_eq(&"(").is_some() {
                let mut depth = 1usize;
                while depth > 0 {
                    match tokens.next() {
                        Some("(") => depth += 1,
                        Some(")") => depth -= 1,
                        Some(_) => {}
                        None => break,
                    }
                }
            }
            continue;
        }
        if token == "final" {
            continue;
        }
        if out.ends_with(is_word) && token.starts_with(is_word) {
            out.push(' ');
        }
        out.push_str(token);
    }
    out
}

/// A type as written in one place.
#[derive(Debug, Clone, Copy)]
struct TypeRef<'a> {
    /// Without type arguments; with dots when qualified.
    text: &'a str,
    file: usize,
    at: usize,
    /// The type whose body the place is in.
    within: Option<usize>,
}

/// A method or constructor.
struct Method<'a> {
    name: &'a str,
    is_constructor: bool,
    /// The types of the parameters, as [`type_text`] writes them. `None` for a
    /// form not read.
    params: Vec<Option<String>>,
    varargs: bool,
    is_static: bool,
    is_private: bool,
    is_public: bool,
}

/// A candidate's method or constructor, and its type's index.
struct Target<'v, 'a> {
    ty: usize,
    method: &'v Method<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Class,
    Interface,
    /// An enum, record or annotation type.
    Other,
    /// The body of an anonymous class or enum constant.
    Body,
}

/// A type one version of a file declares.
struct Type<'a> {
    file: usize,
    /// Empty for a body without a name.
    name: &'a str,
    kind: Kind,
    is_abstract: bool,
    is_public: bool,
    top_level: bool,
    /// Top-level, or a member of such a type: not local or anonymous.
    named: bool,
    /// Where its simple name reaches it.
    scope: Range<usize>,
    /// The type whose body it is in.
    outer: Option<usize>,
    superclass: Option<Option<TypeRef<'a>>>,
    interfaces: Vec<Option<TypeRef<'a>>>,
    methods: Vec<Method<'a>>,
    /// Every variable it declares itself, with the type. `None` for a form not
    /// read: also constants of an interface or enum, and record components.
    fields: HashMap<&'a str, Option<TypeRef<'a>>>,
    /// Lombok may give it methods of a field's type.
    delegates: bool,
    /// Lombok may give it constructors.
    generates_constructors: bool,
}

/// What a method is called on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum On {
    /// A variable of the receiver's type.
    Variable,
    /// The type itself, or a variable of that name that is not an own field or
    /// bound in the caller (see [`Version::may_be_variable`]).
    Type,
    /// `new K(..)`.
    New,
    /// Nothing: a method of the caller's own type.
    Bare,
    /// Nothing: it is the `new K(..)` itself.
    Constructor,
}

/// A call of a method or constructor with a candidate's name.
struct Call<'a> {
    file: usize,
    /// The type of the caller.
    ty: usize,
    /// The method, constructor or field.
    caller: &'a str,
    /// The caller is a field, whose value has the call.
    in_field: bool,
    name: &'a str,
    /// The literals it passes; `None` for any other argument.
    args: Vec<Option<Lit>>,
    on: On,
    /// It has no `this`: in a static method, or in the arguments of
    /// `this(..)` or `super(..)`.
    static_context: bool,
    /// The type it is called on, or that a constructor makes.
    receiver: TypeRef<'a>,
}

/// The names one version of a file binds, besides its types.
#[derive(Default)]
struct Names<'a> {
    /// The source tree the file is in; `None` without a path.
    root: Option<&'a str>,
    package: Option<&'a str>,
    /// Single imports: the simple name, the full path.
    imports: Vec<(&'a str, &'a str)>,
    /// `p` of each `import p.*`.
    globs: Vec<&'a str>,
    /// The simple names of single static imports.
    static_names: Vec<&'a str>,
    /// There is an `import static a.B.*`.
    static_glob: bool,
    type_params: HashSet<&'a str>,
}

/// One version of all Java files of the merge.
struct Version<'a, 'o> {
    opaque: &'o [&'o str],
    files: Vec<Names<'a>>,
    types: Vec<Type<'a>>,
    by_name: HashMap<&'a str, Vec<usize>>,
    calls: Vec<Call<'a>>,
    /// The answers of [`may_be_opaque`](Self::may_be_opaque), by name.
    looked_up: RefCell<HashMap<String, bool>>,
}

impl<'a, 'o> Version<'a, 'o> {
    /// Reads the calls of methods and constructors called one of `names`.
    /// `None` if a file has no tree or a syntax error.
    fn new(
        files: &[&FileAnalysis<'a>],
        opaque: &'o [&'o str],
        names: &HashSet<&str>,
        v: usize,
    ) -> Option<Self> {
        let mut out = Version {
            opaque,
            files: Vec::with_capacity(files.len()),
            types: Vec::new(),
            by_name: HashMap::new(),
            calls: Vec::new(),
            looked_up: RefCell::default(),
        };
        for (file, f) in files.iter().enumerate() {
            let mut bound = out.read(file, &*f.tree(v)?, f.src.get(v)?, names)?;
            bound.root = f.path.map(|path| source_root(path, bound.package));
            out.files.push(bound);
        }
        for (t, ty) in out.types.iter().enumerate() {
            if !ty.name.is_empty() {
                out.by_name.entry(ty.name).or_default().push(t);
            }
        }
        Some(out)
    }

    /// The candidate's method or constructor, if its parameters have these
    /// types and no call can mean another one.
    fn target(&self, c: &Candidate, types: &[String]) -> Option<Target<'_, 'a>> {
        let &[t] = self.by_name.get(c.class)?.as_slice() else {
            return None;
        };
        let ty = self.types.get(t)?;
        if ty.file != c.file
            || !ty.top_level
            || !matches!(ty.kind, Kind::Class | Kind::Interface)
            || self.may_be_opaque(c.class)
        {
            return None;
        }
        let mut methods = ty.methods.iter().filter(|m| m.name == c.method);
        let method = methods.next().filter(|m| !m.varargs)?;
        let alone = methods.next().is_none();
        let same = method
            .params
            .iter()
            .map(Option::as_ref)
            .eq(types.iter().map(Some));
        // An inherited or generated overload with as many parameters.
        // Constructors are not inherited.
        let hidden = if method.is_constructor {
            ty.generates_constructors
        } else {
            ty.superclass.is_some()
                || !ty.interfaces.is_empty()
                || ty.delegates
                || matches!(c.method, "equals" | "wait")
        };
        (alone && same && !hidden).then_some(Target { ty: t, method })
    }

    /// Whether `ty` surely means the primitive or `java.lang` type [`takes`]
    /// knows by that name, where `target` is declared.
    fn knows(&self, target: &Target, ty: &str) -> bool {
        let name = simple(ty);
        if PRIMITIVES.contains(&ty) {
            return true;
        }
        let Some(owner) = self.types.get(target.ty) else {
            return false;
        };
        let written = TypeRef {
            text: ty,
            file: owner.file,
            at: owner.scope.start,
            within: Some(target.ty),
        };
        KNOWN.contains(&name)
            && self.is_jdk(&written, "java.lang", name)
            && self.shows_supertypes(written.within)
    }

    /// The calls of `target` with an argument its new type refuses, in the
    /// order of the files.
    fn wrong_calls(&self, target: &Target<'_, 'a>, types: &Types) -> Vec<Wrong> {
        let mut out = Vec::new();
        for call in self.calls_of(target) {
            let mut wrong = None;
            let mut valid = true;
            for (at, ((old, new), lit)) in types.iter().zip(&call.args).enumerate() {
                let (Some(old), Some(lit)) = (*old, *lit) else {
                    continue;
                };
                // It never compiled.
                valid &= takes(old, lit) != Some(false);
                if wrong.is_none() && new.is_some_and(|new| refuses(old, new, lit)) {
                    wrong = Some((at, lit));
                }
            }
            if let Some((at, lit)) = wrong.filter(|_| valid) {
                out.push((self.caller(call), at, lit));
            }
        }
        out
    }

    /// The calls that surely mean `target`.
    fn calls_of<'v>(&'v self, target: &'v Target<'v, 'a>) -> impl Iterator<Item = &'v Call<'a>> {
        self.calls.iter().filter(move |call| {
            call.name == target.method.name
                && call.args.len() == target.method.params.len()
                && self.resolve(&call.receiver) == Some(target.ty)
                && self.compiles(call, target)
        })
    }

    fn caller(&self, call: &Call) -> Caller {
        let name = match call.in_field {
            true => format!("{} =", call.caller),
            false => call.caller.to_string(),
        };
        (call.file, self.path(call.ty), name)
    }

    /// Whether `call` surely means `target`, whose type its receiver names,
    /// and is no error for another reason than its arguments.
    fn compiles(&self, call: &Call, target: &Target) -> bool {
        let method = target.method;
        // A method may have the name of a class.
        if method.is_constructor != (call.on == On::Constructor) {
            return false;
        }
        let Some(ty) = self.types.get(target.ty) else {
            return false;
        };
        let package = |file: usize| self.files.get(file).map(|f| f.package);
        let visible = if method.is_private {
            self.outermost(call.ty) == Some(target.ty)
        } else {
            let is_public = method.is_public || ty.kind == Kind::Interface;
            package(call.file) == package(ty.file) || (ty.is_public && is_public)
        };
        if !visible {
            return false;
        }
        let creates = ty.kind == Kind::Class && !ty.is_abstract;
        match call.on {
            // A static method of an interface is called on its name only.
            On::Variable => !(method.is_static && ty.kind == Kind::Interface),
            On::Type => method.is_static && !self.may_be_variable(&call.receiver),
            On::New => creates,
            On::Bare => call.ty == target.ty && (method.is_static || !call.static_context),
            On::Constructor => creates,
        }
    }

    /// Whether a field or static import in scope at `of` may have its name:
    /// Java then takes the name for the variable, not the type.
    fn may_be_variable(&self, of: &TypeRef) -> bool {
        let Some(here) = self.files.get(of.file) else {
            return true;
        };
        if here.static_glob || here.static_names.contains(&of.text) {
            return true;
        }
        let Some(around) = self.around(of.within) else {
            return true;
        };
        around
            .into_iter()
            .filter_map(|t| self.types.get(t))
            .any(|ty| ty.fields.contains_key(of.text))
    }

    /// The top-level type around `t`, or `t` itself.
    fn outermost(&self, t: usize) -> Option<usize> {
        let mut t = t;
        while let Some(outer) = self.types.get(t)?.outer {
            t = outer;
        }
        Some(t)
    }

    /// The names of the type and those around it, innermost first.
    fn path(&self, t: usize) -> String {
        let mut out = String::new();
        let mut next = self.types.get(t);
        while let Some(ty) = next {
            out.push_str(ty.name);
            out.push('.');
            next = ty.outer.and_then(|o| self.types.get(o));
        }
        out
    }

    /// Whether `of` means the JDK type `package.name`.
    fn is_jdk(&self, of: &TypeRef, package: &str, name: &str) -> bool {
        let is_full = |path: &str| {
            path.strip_suffix(name)
                .and_then(|p| p.strip_suffix('.'))
                .is_some_and(|p| p == package)
        };
        if of.text != name {
            return is_full(of.text);
        }
        let Some(here) = self.files.get(of.file) else {
            return false;
        };
        if here.type_params.contains(name)
            || self.by_name.contains_key(name)
            || self.may_be_opaque(name)
        {
            return false;
        }
        let mut imports = here.imports.iter().filter(|(n, _)| *n == name).peekable();
        if imports.peek().is_some() {
            return imports.all(|(_, path)| is_full(path));
        }
        package == "java.lang" || here.globs.contains(&package)
    }

    /// Whether a file that can't be read may declare the type `name`.
    fn may_be_opaque(&self, name: &str) -> bool {
        if self.opaque.is_empty() {
            return false;
        }
        if let Some(&known) = self.looked_up.borrow().get(name) {
            return known;
        }
        let words = ["class", "interface", "enum", "record"];
        let found = words.iter().any(|word| {
            let text = format!("{word} {name}");
            self.opaque.iter().any(|o| o.contains(&text))
        });
        self.looked_up.borrow_mut().insert(name.to_string(), found);
        found
    }

    /// The type of the merge that `of` means, if that is certain.
    fn resolve(&self, of: &TypeRef) -> Option<usize> {
        let t = self.lookup(of)?;
        (!self.may_be_opaque(of.text) && self.shows_supertypes(of.within)).then_some(t)
    }

    /// [`resolve`](Self::resolve), if no type not seen is around `of`.
    fn lookup(&self, of: &TypeRef) -> Option<usize> {
        let &[t] = self.by_name.get(of.text)?.as_slice() else {
            return None;
        };
        let ty = self.types.get(t)?;
        let here = self.files.get(of.file)?;
        if here.type_params.contains(of.text) {
            return None;
        }
        if ty.file == of.file {
            return ty.scope.contains(&of.at).then_some(t);
        }
        let there = self.files.get(ty.file)?;
        if !sees(here.root?, there.root?) {
            return None;
        }
        let mut imports = here
            .imports
            .iter()
            .filter(|(n, _)| *n == of.text)
            .peekable();
        let found = if imports.peek().is_some() {
            // Nothing can import from the unnamed package.
            let full = format!("{}.{}", there.package?, of.text);
            imports.all(|(_, path)| *path == full)
        } else {
            // Two files without a package are in the same one here: `sees`
            // found them in one directory, or in a module and its tests.
            here.package == there.package
        };
        (ty.top_level && found).then_some(t)
    }

    /// Whether the merge shows every supertype of `t` and of the types around
    /// it. The member types of one it doesn't show would be in scope.
    fn shows_supertypes(&self, t: Option<usize>) -> bool {
        self.around(t).is_some()
    }

    /// `t`, the types around it and the supertypes of all of them, without
    /// those of [`PLAIN`]. `None` if the merge doesn't show one.
    fn around(&self, t: Option<usize>) -> Option<Vec<usize>> {
        let mut out = Vec::new();
        let mut todo: Vec<usize> = t.into_iter().collect();
        let mut seen: HashSet<usize> = todo.iter().copied().collect();
        while let Some(t) = todo.pop() {
            let ty = self.types.get(t)?;
            out.push(t);
            if ty.kind == Kind::Body {
                return None;
            }
            let mut next: Vec<usize> = ty.outer.into_iter().collect();
            for up in ty.superclass.iter().chain(&ty.interfaces) {
                let up = up.as_ref()?;
                if PLAIN.iter().any(|(p, name)| self.is_jdk(up, p, name)) {
                    continue;
                }
                next.push(self.lookup(up).filter(|_| !self.may_be_opaque(up.text))?);
            }
            todo.extend(next.into_iter().filter(|t| seen.insert(*t)));
        }
        Some(out)
    }

    /// Add what `tree`, the version's text `src` of `file`, declares and
    /// calls.
    fn read(
        &mut self,
        file: usize,
        tree: &Tree,
        src: &'a str,
        names: &HashSet<&str>,
    ) -> Option<Names<'a>> {
        if tree.root_node().has_error() {
            return None;
        }
        let mut bound = Names::default();
        let mut callables = Callables::new();
        // The types around the current node, innermost last: end byte, index.
        let mut around: Vec<(usize, usize)> = Vec::new();
        walk_with_parents(tree, |node, parents| {
            while around.last().is_some_and(|a| node.start_byte() >= a.0) {
                around.pop();
            }
            let within = around.last().map(|a| a.1);
            let place = Place { src, file, within };
            let parent = parents.last().copied();
            if let Some(mut ty) = declared(node, parent, &place) {
                let outer = within.and_then(|t| self.types.get(t));
                ty.named = ty.top_level
                    || (ty.kind != Kind::Body
                        && outer.is_some_and(|o| o.named)
                        && parent.is_some_and(|p| is_type_body(p.kind())));
                around.push((node.end_byte(), self.types.len()));
                self.types.push(ty);
                return;
            }
            match node.kind() {
                "package_declaration" => bound.package = path(node).and_then(|n| text(n, src)),
                "import_declaration" => import(node, src, &mut bound),
                "type_parameter" => bound.type_params.extend(
                    children(node)
                        .into_iter()
                        .find(|c| c.kind() == "type_identifier")
                        .and_then(|n| text(n, src)),
                ),
                "method_declaration" | "constructor_declaration" => {
                    if let Some(ty) = within.and_then(|t| self.types.get_mut(t)) {
                        ty.methods.extend(method(node, &place));
                    }
                }
                "field_declaration" => {
                    if let Some(ty) = within.and_then(|t| self.types.get_mut(t)) {
                        for d in children(node) {
                            if let Some(name) = declared_name(d, "variable_declarator", src) {
                                ty.fields.insert(name, place.variable(node, d));
                            }
                        }
                    }
                }
                // Only their names count: they hide a type.
                "constant_declaration" => {
                    if let Some(ty) = within.and_then(|t| self.types.get_mut(t)) {
                        for d in children(node) {
                            if let Some(name) = declared_name(d, "variable_declarator", src) {
                                ty.fields.insert(name, None);
                            }
                        }
                    }
                }
                "enum_constant" => {
                    if let Some(ty) = within.and_then(|t| self.types.get_mut(t)) {
                        if let Some(name) = declared_name(node, "enum_constant", src) {
                            ty.fields.insert(name, None);
                        }
                    }
                }
                "marker_annotation" | "annotation" => {
                    let name = node.child_by_field_name("name").and_then(|n| text(n, src));
                    if name.map_or(true, |n| n.contains("Delegate")) {
                        for &(_, t) in &around {
                            if let Some(ty) = self.types.get_mut(t) {
                                ty.delegates = true;
                            }
                        }
                    }
                }
                "method_invocation" | "object_creation_expression" => {
                    let owner = within.and_then(|t| Some((t, self.types.get(t)?)));
                    if let Some((t, ty)) = owner.filter(|(_, ty)| ty.named) {
                        let call = call(node, parents, names, &place, (t, ty), &mut callables);
                        self.calls.extend(call);
                    }
                }
                _ => {}
            }
        });
        // A field may be declared after the method that uses it.
        let types = &self.types;
        self.calls.retain_mut(|call| {
            if call.file != file || call.receiver.within.is_some() {
                return true;
            }
            let field = types
                .get(call.ty)
                .and_then(|ty| ty.fields.get(call.receiver.text));
            match field {
                Some(Some(ty)) => {
                    call.receiver = *ty;
                    call.on = On::Variable;
                    true
                }
                None if call.on == On::Type => {
                    call.receiver.within = Some(call.ty);
                    true
                }
                _ => false,
            }
        });
        Some(bound)
    }
}

/// Where a node is.
struct Place<'a> {
    src: &'a str,
    file: usize,
    within: Option<usize>,
}

impl<'a> Place<'a> {
    /// The type written at `node`: `T`, `a.b.T` or `T<..>`.
    fn type_ref(&self, node: Node) -> Option<TypeRef<'a>> {
        let node = match node.kind() {
            "generic_type" => children(node)
                .into_iter()
                .next()
                .filter(|n| n.kind() == "type_identifier")?,
            _ => node,
        };
        let text = text(node, self.src)?;
        let plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.');
        let read = matches!(node.kind(), "type_identifier" | "scoped_type_identifier");
        (read && text.chars().all(plain)).then_some(TypeRef {
            text,
            file: self.file,
            at: node.start_byte(),
            within: self.within,
        })
    }

    /// The type of the variable `declarator` of the declaration `node`.
    fn variable(&self, node: Node, declarator: Node) -> Option<TypeRef<'a>> {
        if declarator.child_by_field_name("dimensions").is_some() {
            return None;
        }
        self.type_ref(node.child_by_field_name("type")?)
            // An unseen `within` marks a field not looked up yet.
            .filter(|ty| ty.within.is_some())
    }

    /// The types a `superclass` or `type_list` names.
    fn types(&self, list: Node) -> Vec<Option<TypeRef<'a>>> {
        children(list)
            .into_iter()
            .filter(|n| n.is_named())
            .map(|n| self.type_ref(n))
            .collect()
    }
}

/// The type `node` declares, or whose body it is when that has no name.
fn declared<'a>(node: Node, parent: Option<Node>, place: &Place<'a>) -> Option<Type<'a>> {
    let parent = parent?;
    let kind = match node.kind() {
        "class_declaration" => Kind::Class,
        "interface_declaration" => Kind::Interface,
        "record_declaration" | "enum_declaration" | "annotation_type_declaration" => Kind::Other,
        "class_body"
            if matches!(
                parent.kind(),
                "object_creation_expression" | "enum_constant"
            ) =>
        {
            Kind::Body
        }
        _ => return None,
    };
    let mut ty = Type {
        file: place.file,
        name: "",
        kind,
        is_abstract: has_modifier(node, "abstract"),
        is_public: has_modifier(node, "public"),
        top_level: parent.kind() == "program",
        named: false,
        scope: 0..0,
        outer: place.within,
        superclass: None,
        interfaces: Vec::new(),
        methods: Vec::new(),
        fields: HashMap::new(),
        delegates: false,
        generates_constructors: false,
    };
    if kind == Kind::Body {
        return Some(ty);
    }
    // A name that can't be read must not look like a body without one.
    ty.name = node
        .child_by_field_name("name")
        .and_then(|n| text(n, place.src))
        .unwrap_or("?");
    ty.scope = match parent.kind() {
        "program" | "class_body" | "interface_body" | "annotation_type_body" => parent.byte_range(),
        "enum_body_declarations" => parent.parent().unwrap_or(parent).byte_range(),
        // A local type, from its declaration on.
        _ => node.start_byte()..parent.end_byte(),
    };
    for child in children(node) {
        match child.kind() {
            "superclass" => ty.superclass = Some(place.types(child).pop().flatten()),
            "super_interfaces" | "extends_interfaces" => {
                for list in children(child) {
                    if list.kind() == "type_list" {
                        ty.interfaces.extend(place.types(list));
                    }
                }
            }
            "modifiers" => {
                ty.generates_constructors = children(child)
                    .into_iter()
                    .filter(|a| is_annotation(a.kind()))
                    .any(|a| {
                        let name = a.child_by_field_name("name");
                        name.and_then(|n| text(n, place.src)).map_or(true, |n| {
                            let simple = n.rsplit('.').next().unwrap_or(n).trim();
                            LOMBOK_CONSTRUCTORS.contains(&simple)
                        })
                    });
            }
            // The components of a record.
            "formal_parameters" => {
                for param in children(child) {
                    let name = match param.kind() {
                        "spread_parameter" => children(param)
                            .into_iter()
                            .find_map(|d| declared_name(d, "variable_declarator", place.src)),
                        _ => declared_name(param, "formal_parameter", place.src),
                    };
                    ty.fields.extend(name.map(|name| (name, None)));
                }
            }
            _ => {}
        }
    }
    Some(ty)
}

/// Whether the declaration `node` has the modifier `word`.
fn has_modifier(node: Node, word: &str) -> bool {
    children(node)
        .into_iter()
        .filter(|c| c.kind() == "modifiers")
        .any(|c| children(c).iter().any(|m| m.kind() == word))
}

fn is_type_body(kind: &str) -> bool {
    matches!(
        kind,
        "class_body" | "interface_body" | "enum_body_declarations" | "annotation_type_body"
    )
}

fn method<'a>(node: Node, place: &Place<'a>) -> Option<Method<'a>> {
    let params: Vec<Node> = children(node.child_by_field_name("parameters")?)
        .into_iter()
        .filter(|n| n.is_named() && n.kind() != "receiver_parameter")
        .collect();
    Some(Method {
        name: text(node.child_by_field_name("name")?, place.src)?,
        is_constructor: node.kind() == "constructor_declaration",
        params: params.iter().map(|p| param_type(*p, place.src)).collect(),
        is_static: has_modifier(node, "static"),
        is_private: has_modifier(node, "private"),
        is_public: has_modifier(node, "public"),
        varargs: params.iter().any(|p| p.kind() != "formal_parameter"),
    })
}

/// The type of the `formal_parameter` `node`; `None` for `int n[]`.
fn param_type(node: Node, src: &str) -> Option<String> {
    if node.child_by_field_name("dimensions").is_some() {
        return None;
    }
    let ty = text(node.child_by_field_name("type")?, src)?;
    Some(type_text(Tokens(ty)))
}

/// The names bound in each caller, by node: one with many calls is read once.
type Callables<'t, 'a> = HashMap<usize, HashMap<&'a str, Vec<Binder<'t>>>>;

/// A place that binds a name in a caller.
struct Binder<'t> {
    /// The declaration with the type and its declarator; `None` for a form
    /// not followed.
    typed: Option<(Node<'t>, Node<'t>)>,
    scope: Range<usize>,
}

/// The class `new K(..)` creates. `None` for `outer.new K()`, and with a class
/// body, which may override the method.
fn created(node: Node) -> Option<Node> {
    let parts = children(node);
    let plain = parts.first()?.kind() == "new" && parts.iter().all(|c| c.kind() != "class_body");
    node.child_by_field_name("type").filter(|_| plain)
}

/// The call `node` of a method called one of `names`, on a variable, a type, a
/// new object or nothing, or of the constructor of a class called one of them.
/// A receiver that is a field or a type has no `within`: which of them it is,
/// and the field's type, are not known yet.
fn call<'t, 'a>(
    node: Node<'t>,
    parents: &[Node<'t>],
    names: &HashSet<&str>,
    place: &Place<'a>,
    (t, ty): (usize, &Type<'a>),
    callables: &mut Callables<'t, 'a>,
) -> Option<Call<'a>> {
    let src = place.src;
    let unknown = |name| TypeRef {
        text: name,
        file: place.file,
        at: node.start_byte(),
        within: None,
    };
    let (name, receiver, on) = if node.kind() == "object_creation_expression" {
        let class = place.type_ref(created(node)?)?;
        (class.text, class, On::Constructor)
    } else {
        let name = text(node.child_by_field_name("name")?, src)?;
        if !names.contains(name) {
            return None;
        }
        // `k.super.m()` and the like have more parts.
        if children(node).iter().any(|c| c.kind() == "super") {
            return None;
        }
        let (receiver, on) = match node.child_by_field_name("object") {
            None => {
                let own = TypeRef {
                    within: Some(t),
                    ..unknown(ty.name)
                };
                (own, On::Bare)
            }
            Some(object) => match object.kind() {
                // Unless a variable of the name is found.
                "identifier" => (unknown(text(object, src)?), On::Type),
                "field_access" if object.child_by_field_name("object")?.kind() == "this" => {
                    let parts = children(object);
                    (parts.len() == 3).then_some(())?;
                    let field = object.child_by_field_name("field")?;
                    (unknown(text(field, src)?), On::Variable)
                }
                "object_creation_expression" => (place.type_ref(created(object)?)?, On::New),
                _ => return None,
            },
        };
        (name, receiver, on)
    };
    if !names.contains(name) {
        return None;
    }
    let args = children(node.child_by_field_name("arguments")?)
        .into_iter()
        .filter(|n| n.is_named())
        .map(|n| Lit::read(n, src))
        .collect();

    let mut static_context = false;
    let mut callable = None;
    let mut field = None;
    // The parent visited before `up`.
    let mut below: Option<Node> = None;
    for &up in parents.iter().rev() {
        match up.kind() {
            "method_declaration" | "constructor_declaration" => {
                callable = Some(up);
                break;
            }
            "explicit_constructor_invocation" => static_context = true,
            // An initializer, or a compact constructor.
            "compact_constructor_declaration" | "static_initializer" => return None,
            "field_declaration" | "constant_declaration" => {
                if on != On::Constructor {
                    return None;
                }
                // Not the first declarator met: a lambda may have local ones.
                field = Some(below.filter(|d| d.kind() == "variable_declarator")?);
                break;
            }
            kind if is_type_body(kind) || kind == "enum_body" => return None,
            _ => {}
        }
        below = Some(up);
    }
    if let Some(declarator) = field {
        return Some(Call {
            file: place.file,
            ty: t,
            caller: text(declarator.child_by_field_name("name")?, src)?,
            in_field: true,
            name,
            args,
            on,
            static_context: false,
            receiver,
        });
    }
    let callable = callable?;
    static_context |= has_modifier(callable, "static");
    let (receiver, on) = if on == On::Type {
        let binders = callables
            .entry(callable.id())
            .or_insert_with(|| binders(callable, src));
        match binders.get(receiver.text).map(Vec::as_slice) {
            None => (receiver, on),
            Some([one]) if one.scope.contains(&node.start_byte()) => {
                let (declaration, declarator) = one.typed?;
                (place.variable(declaration, declarator)?, On::Variable)
            }
            Some(_) => return None,
        }
    } else {
        (receiver, on)
    };
    Some(Call {
        file: place.file,
        ty: t,
        caller: text(callable.child_by_field_name("name")?, src)?,
        in_field: false,
        name,
        args,
        on,
        static_context,
        receiver,
    })
}

/// Every name bound inside `callable`, with where it is bound.
fn binders<'t, 'a>(callable: Node<'t>, src: &'a str) -> HashMap<&'a str, Vec<Binder<'t>>> {
    let mut out: HashMap<&'a str, Vec<Binder>> = HashMap::new();
    let params = callable.child_by_field_name("parameters");
    let mut todo = vec![callable];
    while let Some(node) = todo.pop() {
        let parts = children(node);
        // The names bound right in `node`, and how to read the type.
        let other = |name: Option<Node<'t>>| {
            let binder = Binder {
                typed: None,
                scope: callable.byte_range(),
            };
            (name, binder)
        };
        let mut found: Vec<(Option<Node<'t>>, Binder)> = Vec::new();
        match node.kind() {
            "formal_parameters" => {
                let own = params == Some(node);
                for p in parts.iter().filter(|p| p.kind() == "formal_parameter") {
                    let binder = Binder {
                        typed: own.then_some((*p, *p)),
                        scope: callable.byte_range(),
                    };
                    found.push((p.child_by_field_name("name"), binder));
                }
            }
            "local_variable_declaration" => {
                // To the end of the block around it, from the end on: an
                // initializer can't use the variable.
                let end = node.parent().map_or(node.end_byte(), |p| p.end_byte());
                for d in parts.iter().filter(|d| d.kind() == "variable_declarator") {
                    let binder = Binder {
                        typed: Some((node, *d)),
                        scope: d.end_byte()..end,
                    };
                    found.push((d.child_by_field_name("name"), binder));
                }
            }
            "enhanced_for_statement" => {
                let binder = Binder {
                    typed: Some((node, node)),
                    scope: node
                        .child_by_field_name("body")
                        .map_or(0..0, |b| b.byte_range()),
                };
                found.push((node.child_by_field_name("name"), binder));
            }
            // Those of a local variable are done above.
            "field_declaration" | "constant_declaration" | "spread_parameter" => {
                for d in parts.iter().filter(|d| d.kind() == "variable_declarator") {
                    found.push(other(d.child_by_field_name("name")));
                }
            }
            "catch_formal_parameter" | "resource" | "instanceof_expression" => {
                found.push(other(node.child_by_field_name("name")));
            }
            "lambda_expression" => {
                let single = node.child_by_field_name("parameters");
                found.push(other(single.filter(|p| p.kind() == "identifier")));
            }
            "inferred_parameters" | "type_pattern" | "record_pattern_component" => {
                let names = parts.iter().filter(|c| c.kind() == "identifier");
                found.extend(names.map(|n| other(Some(*n))));
            }
            _ => {}
        }
        for (name, binder) in found {
            if let Some(name) = name.and_then(|n| text(n, src)) {
                out.entry(name).or_default().push(binder);
            }
        }
        todo.extend(parts);
    }
    out
}

/// Visit every node of `tree` with its parents, the root first. Iterative, as
/// [`super::walk`].
fn walk_with_parents<'t>(tree: &'t Tree, mut visit: impl FnMut(Node<'t>, &[Node<'t>])) {
    let mut cursor = tree.walk();
    let mut parents = Vec::new();
    loop {
        let node = cursor.node();
        visit(node, &parents);
        if cursor.goto_first_child() {
            parents.push(node);
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
            parents.pop();
        }
    }
}

/// The source tree of the file at `path`: its directory without those of its
/// package, or the whole directory when that doesn't end in them.
fn source_root<'a>(path: &'a str, package: Option<&str>) -> &'a str {
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let Some(package) = package.map(|p| p.replace('.', "/")) else {
        return dir;
    };
    match dir.strip_suffix(package.as_str()) {
        Some("") => "",
        // `ap` does not end in the directory `p`.
        Some(root) => root.strip_suffix('/').unwrap_or(dir),
        None => dir,
    }
}

/// Whether code in the source tree `from` surely sees the types of the tree
/// `to`: the same tree, or the main tree of the module `from` tests.
fn sees(from: &str, to: &str) -> bool {
    let tests = || {
        let module = to.strip_suffix("src/main/java")?;
        let set = from
            .strip_prefix(module)?
            .strip_prefix("src/")?
            .strip_suffix("/java")?;
        let is_test = set == "test" || (set.ends_with("Test") && !set.contains('/'));
        Some(is_test && (module.is_empty() || module.ends_with('/')))
    };
    from == to || tests() == Some(true)
}

/// Add the name an import binds and its path, or the package of `a.*`.
fn import<'a>(node: Node, src: &'a str, names: &mut Names<'a>) {
    let Some(path) = path(node) else {
        return;
    };
    let Some(full) = text(path, src) else {
        return;
    };
    let parts = children(node);
    let is_static = parts.iter().any(|c| c.kind() == "static");
    if parts.iter().any(|c| c.kind() == "asterisk") {
        names.globs.push(full);
        names.static_glob |= is_static;
        return;
    }
    let name = text(path.child_by_field_name("name").unwrap_or(path), src);
    names.imports.extend(name.map(|n| (n, full)));
    names.static_names.extend(name.filter(|_| is_static));
}

/// The name in a `package` or `import` declaration.
fn path(node: Node) -> Option<Node> {
    children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "identifier" | "scoped_identifier"))
}

/// The name `node` declares if it is of this kind.
fn declared_name<'a>(node: Node, kind: &str, src: &'a str) -> Option<&'a str> {
    (node.kind() == kind).then_some(())?;
    text(node.child_by_field_name("name")?, src)
}

fn is_annotation(kind: &str) -> bool {
    matches!(kind, "annotation" | "marker_annotation")
}

#[cfg(test)]
mod tests {
    use super::super::{analyze_file, reparsed, FileVersions};
    use super::*;

    #[test]
    fn parameter_types_are_read_from_the_text() {
        for (text, want) in [
            ("static int f(int n) {", Some(&["int"][..])),
            ("int f() {", Some(&[])),
            ("<T> T f(T a, final  int b);", Some(&["T", "int"])),
            (
                "int f(Map < String, List<Integer> > m, int[] a) {",
                Some(&["Map<String,List<Integer>>", "int[]"]),
            ),
            ("int f(List<? extends A> a) {", Some(&["List<?extends A>"])),
            (
                "@f(x = \")\", y = (1)) @a.f(2) int f(@A(b = {1, 2}) @c.B final String s) {",
                Some(&["String"]),
            ),
            (
                "/** f(long n) */ int f(/* a, b */ int n, // c\n java.lang.String s) {",
                Some(&["int", "java.lang.String"]),
            ),
            (
                "@A(\"\"\"\n f(\"a\" \"\"\") int f(char c) {",
                Some(&["char"]),
            ),
            ("int f(int n) { return f(\"a\"); }", Some(&["int"])),
            ("int f(é ü) {", Some(&["é"])),
            // Not read, or not a method `f`.
            ("int f(int... n) {", None),
            ("int f(n) {", None),
            ("int f = f(1);", None),
            ("class f { f(int n) {} }", None),
            ("int g(int n) {", None),
            ("int f(int n", None),
            ("int f(List<", None),
            ("int f(int n /*", None),
            ("\"", None),
            ("", None),
        ] {
            let want = want.map(|types| types.iter().map(|t| t.to_string()).collect());
            assert_eq!(param_types(text, "f"), want, "{text:?}");
        }
    }

    /// As `javac` 21 has it, for a method with one parameter of the type.
    #[test]
    fn a_type_takes_the_literals_java_allows() {
        use Lit::*;
        let numbers = &[Int, Long, Float, Double, Null][..];
        for (ty, want) in [
            ("boolean", &[Bool][..]),
            ("char", &[Char]),
            ("byte", &[]),
            ("short", &[]),
            ("int", &[Int, Char]),
            ("long", &[Int, Long, Char]),
            ("float", &[Int, Long, Float, Char]),
            ("double", &[Int, Long, Float, Double, Char]),
            ("Boolean", &[Bool, Null]),
            ("Character", &[Char, Null]),
            ("Integer", &[Int, Null]),
            ("Long", &[Long, Null]),
            ("Float", &[Float, Null]),
            ("Double", &[Double, Null]),
            ("Byte", &[Null]),
            ("Short", &[Null]),
            ("String", &[Str, Null]),
            ("Object", &Lit::ALL),
            ("Number", numbers),
            ("CharSequence", &[Str, Null]),
            ("T", &[]),
        ] {
            let taken = Lit::ALL.map(|lit| takes(ty, lit));
            assert_eq!(
                taken.map(|t| t == Some(true)),
                Lit::ALL.map(|lit| want.contains(&lit)),
                "{ty}"
            );
            // A refusal is certain only for types without subtypes.
            let open = matches!(ty, "Number" | "CharSequence" | "T");
            assert_eq!(taken.contains(&None), open, "{ty}");
            assert!(!open || !taken.contains(&Some(false)), "{ty}");
            let known = PRIMITIVES.contains(&ty) || KNOWN.contains(&ty);
            assert_eq!(known, ty != "T", "{ty}");
        }
    }

    /// The findings, and whether a dropped tree was parsed again.
    fn cost(files: &[[&str; 4]]) -> (usize, bool) {
        let files: Vec<FileAnalysis> = files
            .iter()
            .zip(["p/K.java", "p/U.java"])
            .map(|(&[base, ours, theirs, merged], path)| {
                let f = FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                };
                analyze_file(&f, false).unwrap()
            })
            .collect();
        let mut out = Vec::new();
        let peak = reparsed::peak_of(|| run(&files, &[], None, &mut out));
        (out.len(), peak > 0)
    }

    #[test]
    fn trees_are_read_only_after_a_parameter_type_changed() {
        let k = |head: &str| format!("package p;\n\nclass K {{\n    {head}\n    }}\n}}\n");
        let u = |body: &str| {
            format!("package p;\n\nclass U {{\n    void u() {{\n        {body}\n    }}\n}}\n")
        };
        let int = k("static void f(int n) {");
        let used = u("K.f(1);");
        let run = |new: &str, u: &str| {
            let new = k(new);
            cost(&[[&int, &new, &int, &new], ["", "", u, u]])
        };
        assert_eq!(run("static void f(String n) {", &used), (1, true));
        for (name, new, u) in [
            (
                "a body edit",
                "static void f(int n) { g(\"f(long n)\");",
                &used,
            ),
            ("a renamed parameter", "static void f(final int m) {", &used),
            ("a return type", "static int f(int n) {", &used),
            ("a wider type", "static void f(long n) {", &used),
            ("another count", "static void f(String n, int m) {", &used),
            ("no call", "static void f(String n) {", &u("K.ff(1);")),
        ] {
            assert_eq!(run(new, u), (0, false), "{name}");
        }
        let new = k("static void f(String n) {");
        let same_side = [[&*int, &new, &int, &new], ["", &used, "", &used]];
        assert_eq!(cost(&same_side), (0, false), "a call on the same side");
    }

    #[test]
    fn trees_are_read_for_a_field_only_after_a_parameter_type_changed() {
        let k = |head: &str| format!("package p;\n\nclass K {{\n    {head}\n    }}\n}}\n");
        let int = k("K(int n) {");
        let u = "package p;\n\nclass U {\n    K k = new K(1);\n}\n";
        for (head, want) in [
            ("K(String n) {", (1, true)),
            ("K(long n) {", (0, false)),
            ("K(int n) { g(\"K(String n)\");", (0, false)),
        ] {
            let new = k(head);
            let files = [[&*int, &new, &int, &new], ["", "", u, u]];
            assert_eq!(cost(&files), want, "{head}");
        }
    }
}
