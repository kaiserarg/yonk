//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes a Java
//! method return `void` or a `java.util.Optional`, the other adds a call that
//! uses the old result, such as `A.load() + 1`, `A.load().length()` or
//! `int n = A.load();`. Git merges this cleanly, but the result does not
//! compile (`'void' type not allowed here`, `cannot find symbol`,
//! `incompatible types`).
//!
//! # What counts
//!
//! A method `m` of a top-level class or interface `K`, the only `m` there in
//! every version, whose return type one side changed and the merge kept. A call
//! counts when it has as many arguments, is in a method or constructor, and is
//! one of:
//!
//! - `k.m(..)` or `this.k.m(..)`, where `k` is a parameter, local, `for`
//!   variable or own field written with the type `K`;
//! - `K.m(..)`, where `m` is static and no variable `K` may be in scope;
//! - `new K(..).m(..)`, where `K` is a class that is not abstract;
//! - a bare `m(..)` right in a method or constructor of `K`, not in a type
//!   inside it, and for an instance method not from a static context.
//!
//! A finding needs a use of such a call that the other side added and that the
//! new type does not allow:
//!
//! - `void`: a method, field or element of the result; an operand; a cast; the
//!   value of a variable, assignment, array initializer or `return`; an
//!   argument; the condition of an `if`, `while`, `do`, `for` or `switch`. A
//!   call that is a statement of its own is fine, also in the head of a `for`.
//! - `Optional`: a call of a method on the result that is not in [`OPTIONAL`];
//!   a local variable set directly from the call, as in `int n = K.m();`, whose
//!   type is written exactly as the old return type and is not `Object`.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: overloads, also those a supertype or Lombok may add; a name that may
//! mean another type (declared twice, a type parameter, imported from
//! elsewhere, or in a type with a supertype not seen, whose member types are in
//! scope); an `Optional` that may not be the one of `java.util`; for an
//! `Optional`, a file that mentions Lombok's `ExtensionMethod`, which adds
//! methods to a type; a file with a syntax error. Nothing is reported when the
//! side that changed the type already has such a use: it was broken before the
//! merge.
//!
//! A type in another file is found as in the `override_java` module. Two files
//! without a package see each other when they are in the same directory. A class
//! `Optional` of the package wins over `import java.util.*`, so with only that
//! import and a repository to look in, nothing is reported if the repository
//! has an `Optional.java` or can't be listed. One in a file of another name, or
//! without a repository, is not noticed.
//!
//! # Known misses
//!
//! - Calls: in a lambda, in a field or static initializer, in an anonymous or
//!   local class, or in a type with a supertype not seen; inherited ones;
//!   `this.m()`, `p.K.m()`, `(new K()).m()`, `new K() { .. }.m()`; a bare call
//!   in a nested class of a method of the class around it.
//! - Uses: through a variable, as in `var x = K.m(); x.length()`; a method
//!   reference `K.m()::f`; for `void` also `for (T x : K.m())`, `throw`,
//!   `yield`, `assert` and `synchronized`; for an `Optional` also a field, as
//!   in `K.m().length`, a method that `Optional` has with other parameters, as
//!   in `K.m().get(0)`, and as a value of the old type: a field, assignment,
//!   `return`, argument, operand or `try` resource, a local whose type is
//!   another one that does not fit (`long n` for an old `int`) or is spelled in
//!   another way, and `int n[]`.
//! - Types: `OptionalInt` and the like, and any other change of the type.
//!
//! # Cost
//!
//! Nothing but a look at the entities' headers unless one side made a Java
//! method return `void` or something with the word `Optional`, and the other
//! changed a Java file that has its name. Then one walk of each Java file of
//! the merged text, and of the input versions only when the merged text has a
//! use that the new type does not allow.

use super::{FileAnalysis, Finding, FindingKind, MergeSide, RepoFiles, BASE, MERGED, OURS, THEIRS};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The methods of `java.util.Optional`, also those of `Object`.
const OPTIONAL: &[&str] = &[
    "get",
    "isPresent",
    "isEmpty",
    "ifPresent",
    "ifPresentOrElse",
    "filter",
    "map",
    "flatMap",
    "or",
    "stream",
    "orElse",
    "orElseGet",
    "orElseThrow",
    "empty",
    "of",
    "ofNullable",
    "equals",
    "hashCode",
    "toString",
    "getClass",
    "notify",
    "notifyAll",
    "wait",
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

/// A method whose return type one side changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Candidate<'f> {
    file: usize,
    class: &'f str,
    method: &'f str,
    /// The side that changed it.
    side: MergeSide,
}

/// What a method returns now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Now {
    Void,
    /// A `java.util.Optional`.
    Optional,
}

/// How a call's result is used. In a file with several uses, the first in this
/// order is the one reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Usage<'a> {
    /// This method is called on it.
    Method(&'a str),
    /// The value of a local written with this type, which is not one an
    /// `Optional` fits.
    Local(&'a str),
    /// Any other way that needs a value.
    Value,
}

/// A caller: the file, its type with the types around it, its name.
type Caller = (usize, String, String);

/// How many uses the new type does not allow, by caller and by how the result
/// is used; that is always [`Usage::Value`] for `void`.
type Stale<'a> = BTreeMap<(Caller, Usage<'a>), usize>;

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
    let mut broken: Vec<(Candidate, Now, Stale)> = Vec::new();
    for c in candidates {
        let Some(target) = merged.target(&c) else {
            continue;
        };
        let Some(now) = merged.now(target.method) else {
            continue;
        };
        let stale = merged.stale(&target, now);
        if !stale.is_empty() {
            broken.push((c, now, stale));
        }
    }
    if broken.is_empty() {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (version(BASE), version(OURS), version(THEIRS))
    else {
        return;
    };
    // Whether the repository surely has no class `Optional` of its own.
    let mut no_other: Option<bool> = None;
    for (c, now, stale) in broken {
        let versions = match c.side {
            MergeSide::Ours => [&base, &ours, &theirs, &merged],
            MergeSide::Theirs => [&base, &theirs, &ours, &merged],
        };
        let Some((added, by_glob)) = added(&c, now, stale, versions) else {
            continue;
        };
        if added.is_empty() {
            continue;
        }
        if let Some(repo) = repo.filter(|_| now == Now::Optional && by_glob) {
            let sure = *no_other.get_or_insert_with(|| {
                let found = repo.files_named(&["Optional.java".to_string()]);
                found.is_some_and(|found| found.is_empty())
            });
            if !sure {
                continue;
            }
        }
        let (side, other) = (c.side.name(), c.side.other().name());
        let what = format!("`{}.{}`", c.class, c.method);
        let to = match now {
            Now::Void => "`void`",
            Now::Optional => "an `Optional`",
        };
        for (file, usage) in added {
            let used = match usage {
                Usage::Value => "a call that uses its result".to_string(),
                Usage::Method(method) => {
                    format!("a call of `{method}` on its result, which `Optional` does not have")
                }
                Usage::Local(ty) => format!("a variable of type `{ty}` set to its result"),
            };
            out.push(Finding {
                path: files.get(file).and_then(|f| f.path).map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: c.method.to_string(),
                side: Some(c.side),
                message: format!("{side} made {what} return {to}, but {other} added {used}"),
            });
        }
    }
}

/// The files where the other side added a use of the candidate that its new
/// type does not allow, each with how the result is used, and whether the type
/// has its name from an `import p.*`. `stale` holds those uses of the
/// merged text. `None` when unclear, or broken before the merge.
fn added<'a>(
    c: &Candidate,
    now: Now,
    stale: Stale<'a>,
    [base, changer, caller, merged]: [&Version<'a, '_>; 4],
) -> Option<(BTreeMap<usize, Usage<'a>>, bool)> {
    let in_base = base.target(c)?;
    let in_changer = changer.target(c)?;
    let in_caller = caller.target(c)?;
    let in_merged = merged.target(c)?;
    let [old, new, kept, result] =
        [&in_base, &in_changer, &in_caller, &in_merged].map(|t| t.method);
    if [new, kept, result].iter().any(|m| m.argc != old.argc)
        || old.returns == "void"
        || kept.returns != old.returns
        || result.returns != new.returns
        || changer.now(new) != Some(now)
        || !changer.stale(&in_changer, now).is_empty()
    {
        return None;
    }
    let before = base.stale(&in_base, now);
    let after = caller.stale(&in_caller, now);
    let mut out = BTreeMap::new();
    let is_array = old.is_array || kept.is_array;
    for key in stale.into_keys() {
        // Only the old type itself surely fitted before the merge.
        if matches!(key.1, Usage::Local(ty) if is_array || ty != old.returns) {
            continue;
        }
        let count = |uses: &Stale| uses.get(&key).copied().unwrap_or_default();
        if count(&after) > count(&before) {
            let ((file, ..), usage) = key;
            out.entry(file).or_insert(usage);
        }
    }
    Some((out, merged.is_by_glob(result)))
}

/// The methods that one side made return `void` or something with the word
/// `Optional`, when the other side left their header alone and changed a file
/// that has the name. Reads no tree.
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
            let words = ["void", "Optional"];
            if f.src[s] == f.src[BASE] || !words.iter().any(|w| f.src[s].contains(w)) {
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
                let (Some(new), Some(old), Some(kept)) = (
                    f.src[s].get(e.span.clone()),
                    base.get(name),
                    other.get(name),
                ) else {
                    continue;
                };
                if new == *old {
                    continue;
                }
                let (new, old) = (head(new, method), head(old, method));
                let turned = words.iter().any(|w| new.contains(w) && !old.contains(w));
                if turned
                    && head(kept, method) == old
                    && texts.iter().any(|text| text.contains(method))
                {
                    out.push(Candidate {
                        file,
                        class,
                        method,
                        side,
                    });
                }
            }
        }
    }
    out
}

/// The words and signs before the name in the header of the method `text`
/// declares, without comments and what is in parentheses; empty if the name
/// is not found. Only a first look: the syntax trees decide.
fn head<'t>(text: &'t str, method: &str) -> Vec<&'t str> {
    let mut out: Vec<&str> = Vec::new();
    let mut depth = 0usize;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let after = rest.get(c.len_utf8()..).unwrap_or("");
        let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
        let len = match c {
            '/' if after.starts_with('/') => rest.find('\n').unwrap_or(rest.len()),
            '/' if after.starts_with('*') => {
                let end = rest.get(2..).and_then(|r| r.find("*/"));
                end.map_or(rest.len(), |i| i + 4)
            }
            '"' | '\'' => 1 + quoted(after, c),
            _ if is_word(c) => {
                let len = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
                if depth == 0 {
                    out.extend(rest.get(..len));
                }
                len
            }
            _ => {
                match c {
                    '(' if depth == 0 && out.last() == Some(&method) => {
                        out.pop();
                        return out;
                    }
                    '(' => depth += 1,
                    ')' => depth = depth.saturating_sub(1),
                    '{' | ';' if depth == 0 => break,
                    _ if depth == 0 && !c.is_whitespace() => out.extend(rest.get(..c.len_utf8())),
                    _ => {}
                }
                c.len_utf8()
            }
        };
        rest = rest.get(len..).unwrap_or("");
    }
    Vec::new()
}

/// The length of a literal up to and with its closing `quote`.
fn quoted(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if !escaped && c == quote {
            return i + c.len_utf8();
        }
        escaped = !escaped && c == '\\';
    }
    text.len()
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

struct Method<'a> {
    name: &'a str,
    argc: usize,
    varargs: bool,
    is_static: bool,
    /// The return type as written, without `[]` after the parameters.
    returns: &'a str,
    /// It has `[]` after the parameters.
    is_array: bool,
    /// The same without type arguments; `None` for a form not read, such as an
    /// array.
    result: Option<TypeRef<'a>>,
}

/// A method, and its type's index.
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
}

/// A call of a method with a candidate's name whose result is used.
struct Call<'a> {
    file: usize,
    /// The type of the caller.
    ty: usize,
    caller: &'a str,
    name: &'a str,
    argc: usize,
    on: On,
    /// It has no `this`: in a static method, or in the arguments of
    /// `this(..)` or `super(..)`.
    static_context: bool,
    /// The type it is called on.
    receiver: TypeRef<'a>,
    usage: Usage<'a>,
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
    /// Lombok's `@ExtensionMethod` may add methods to any type here.
    extends_types: bool,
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
    /// Reads the calls of methods called one of `names`. `None` if a file has
    /// no tree or a syntax error.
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
            let src = *f.src.get(v)?;
            let mut bound = out.read(file, &*f.tree(v)?, src, names)?;
            bound.root = f.path.map(|path| source_root(path, bound.package));
            bound.extends_types = src.contains("ExtensionMethod");
            out.files.push(bound);
        }
        for (t, ty) in out.types.iter().enumerate() {
            if !ty.name.is_empty() {
                out.by_name.entry(ty.name).or_default().push(t);
            }
        }
        Some(out)
    }

    /// The candidate's method, if no call can mean another one.
    fn target(&self, c: &Candidate) -> Option<Target<'_, 'a>> {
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
        // An inherited or generated overload with as many parameters.
        let hidden = method.argc > 0
            && (ty.superclass.is_some()
                || !ty.interfaces.is_empty()
                || ty.delegates
                || matches!(c.method, "equals" | "wait"));
        (alone && !hidden).then_some(Target { ty: t, method })
    }

    /// Which of the two types looked for `method` returns.
    fn now(&self, method: &Method) -> Option<Now> {
        if method.returns == "void" {
            return Some(Now::Void);
        }
        let ty = method.result.as_ref()?;
        let sure = self.is_jdk(ty, "java.util", "Optional") && self.shows_supertypes(ty.within);
        sure.then_some(Now::Optional)
    }

    /// Whether only an `import p.*` says which type `method` returns: a type
    /// of the same package would win.
    fn is_by_glob(&self, method: &Method) -> bool {
        method.result.as_ref().map_or(true, |ty| {
            let imports = self.files.get(ty.file).map(|f| &f.imports);
            !ty.text.contains('.')
                && !imports.is_some_and(|i| i.iter().any(|(name, _)| *name == ty.text))
        })
    }

    /// The uses of `target` that are errors once it returns `now`.
    fn stale(&self, target: &Target<'_, 'a>, now: Now) -> Stale<'a> {
        let mut out = Stale::new();
        for call in self.calls_of(target) {
            let usage = match (now, call.usage) {
                (Now::Void, _) => Usage::Value,
                (Now::Optional, Usage::Method(name)) if OPTIONAL.contains(&name) => continue,
                (Now::Optional, Usage::Value) => continue,
                (Now::Optional, usage) => {
                    if self.files.get(call.file).map_or(true, |f| f.extends_types) {
                        continue;
                    }
                    usage
                }
            };
            *out.entry((self.caller(call), usage)).or_default() += 1;
        }
        out
    }

    /// The calls that surely mean `target`.
    fn calls_of<'v>(&'v self, target: &'v Target<'v, 'a>) -> impl Iterator<Item = &'v Call<'a>> {
        self.calls.iter().filter(move |call| {
            call.name == target.method.name
                && call.argc == target.method.argc
                && self.resolve(&call.receiver) == Some(target.ty)
                && self.compiles(call, target)
        })
    }

    fn caller(&self, call: &Call) -> Caller {
        (call.file, self.path(call.ty), call.caller.to_string())
    }

    /// Whether `call` surely means `target`, whose type its receiver names.
    fn compiles(&self, call: &Call, target: &Target) -> bool {
        let Some(ty) = self.types.get(target.ty) else {
            return false;
        };
        let is_static = target.method.is_static;
        match call.on {
            On::Variable => true,
            On::Type => is_static && !self.may_be_variable(&call.receiver),
            On::New => ty.kind == Kind::Class && !ty.is_abstract,
            On::Bare => call.ty == target.ty && (is_static || !call.static_context),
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
        let mut callables = Callables::default();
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
                "method_declaration" => {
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
                "method_invocation" => {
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
    /// The type written at `node`: `T`, `a.b.T`, `T<..>` or `a.b.T<..>`.
    fn type_ref(&self, node: Node) -> Option<TypeRef<'a>> {
        let node = match node.kind() {
            "generic_type" => children(node).into_iter().next()?,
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
        top_level: parent.kind() == "program",
        named: false,
        scope: 0..0,
        outer: place.within,
        superclass: None,
        interfaces: Vec::new(),
        methods: Vec::new(),
        fields: HashMap::new(),
        delegates: false,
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

/// The method `node` declares.
fn method<'a>(node: Node, place: &Place<'a>) -> Option<Method<'a>> {
    let params: Vec<Node> = children(node.child_by_field_name("parameters")?)
        .into_iter()
        .filter(|n| n.is_named() && n.kind() != "receiver_parameter")
        .collect();
    let returns = node.child_by_field_name("type")?;
    let is_array = node.child_by_field_name("dimensions").is_some();
    Some(Method {
        name: text(node.child_by_field_name("name")?, place.src)?,
        argc: params.len(),
        varargs: params.iter().any(|p| p.kind() != "formal_parameter"),
        is_static: has_modifier(node, "static"),
        returns: text(returns, place.src)?,
        is_array,
        result: place.type_ref(returns).filter(|_| !is_array),
    })
}

/// The names bound in callers, by the caller's node: one with many calls is
/// read once.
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

/// How the result of the call `node` is used. `None` for a statement of its
/// own and for a form not read.
fn usage<'a>(node: Node, parents: &[Node], place: &Place<'a>) -> Option<Usage<'a>> {
    let mut below = node;
    for &up in parents.iter().rev() {
        let is = |field: &str| up.child_by_field_name(field) == Some(below);
        return match up.kind() {
            "parenthesized_expression" => {
                below = up;
                continue;
            }
            "method_invocation" if is("object") => {
                text(up.child_by_field_name("name")?, place.src).map(Usage::Method)
            }
            "variable_declarator" => Some(local_type(up, place).map_or(Usage::Value, Usage::Local)),
            // Its other parts are statements.
            "for_statement" if is("condition") => Some(Usage::Value),
            "binary_expression"
            | "unary_expression"
            | "ternary_expression"
            | "cast_expression"
            | "instanceof_expression"
            | "assignment_expression"
            | "argument_list"
            | "array_initializer"
            | "return_statement"
            | "field_access"
            | "array_access"
            | "if_statement"
            | "while_statement"
            | "do_statement"
            | "switch_expression" => Some(Usage::Value),
            _ => None,
        };
    }
    None
}

/// The type the local variable of `declarator` is written with. `None` for a
/// field, for a type an `Optional` fits or that is not written (`var`, Lombok's
/// `val`), and for a form not read, such as `int n[]`.
fn local_type<'a>(declarator: Node, place: &Place<'a>) -> Option<&'a str> {
    if declarator.child_by_field_name("dimensions").is_some() {
        return None;
    }
    let declaration = declarator.parent()?;
    if declaration.kind() != "local_variable_declaration" {
        return None;
    }
    let ty = declaration.child_by_field_name("type")?;
    let known = match ty.kind() {
        "integral_type" | "floating_point_type" | "boolean_type" | "array_type" => true,
        _ => {
            let name = place.type_ref(ty)?.text;
            let name = name.rsplit('.').next().unwrap_or(name);
            !matches!(name, "Object" | "Optional" | "var" | "val")
        }
    };
    known.then(|| text(ty, place.src))?
}

/// The call `node` of a method called one of `names`, on a variable, a type, a
/// new object or nothing, if its result is used. A receiver that is a field or
/// a type has no `within`: which of them it is, and the field's type, are not
/// known yet.
fn call<'t, 'a>(
    node: Node<'t>,
    parents: &[Node<'t>],
    names: &HashSet<&str>,
    place: &Place<'a>,
    (t, ty): (usize, &Type<'a>),
    callables: &mut Callables<'t, 'a>,
) -> Option<Call<'a>> {
    let src = place.src;
    let name = text(node.child_by_field_name("name")?, src)?;
    if !names.contains(name) {
        return None;
    }
    let usage = usage(node, parents, place)?;
    // `k.super.m()` and the like have more parts.
    if children(node).iter().any(|c| c.kind() == "super") {
        return None;
    }
    let unknown = |name| TypeRef {
        text: name,
        file: place.file,
        at: node.start_byte(),
        within: None,
    };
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
    let argc = children(node.child_by_field_name("arguments")?)
        .iter()
        .filter(|n| n.is_named())
        .count();

    let mut static_context = false;
    let mut callable = None;
    for &up in parents.iter().rev() {
        match up.kind() {
            "method_declaration" | "constructor_declaration" => {
                callable = Some(up);
                break;
            }
            "explicit_constructor_invocation" => static_context = true,
            // An initializer, or a compact constructor.
            "lambda_expression" | "compact_constructor_declaration" | "static_initializer" => {
                return None;
            }
            kind if is_type_body(kind) || kind == "enum_body" => return None,
            _ => {}
        }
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
        name,
        argc,
        on,
        static_context,
        receiver,
        usage,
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

/// The children of `n` without comments, anonymous nodes included.
fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.children(&mut c).filter(|n| !n.is_extra()).collect()
}

fn text<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    src.get(n.byte_range())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::analyze;
    use std::path::Path;

    const A: &str = "class A {\n    static int load() {\n        return 1;\n    }\n}\n";
    const VOID: &str = "class A {\n    static void load() {\n        return 1;\n    }\n}\n";
    const B: &str = "class B {\n    int u() {\n        return A.load() + 1;\n    }\n}\n";

    /// The candidates of a merge of `A.java`, `old` in base, on one side and
    /// a new `B.java` on the other.
    fn names(old: &str, a: &str, b: &str) -> Vec<String> {
        let lang = crate::Language::from_path(Path::new("A.java")).unwrap();
        let found =
            [[a, old, "", b], [old, a, b, ""]].map(|[a_ours, a_theirs, b_ours, b_theirs]| {
                let files = [
                    analyze(lang, Some("A.java"), [old, a_ours, a_theirs, a]).unwrap(),
                    analyze(lang, Some("B.java"), ["", b_ours, b_theirs, b]).unwrap(),
                ];
                let files: Vec<&FileAnalysis> = files.iter().collect();
                candidates(&files)
                    .iter()
                    .map(|c| format!("{}.{}", c.class, c.method))
                    .collect::<Vec<_>>()
            });
        assert_eq!(found[0], found[1]);
        found[0].clone()
    }

    /// Without a candidate, the check reads no tree.
    #[test]
    fn other_changes_give_no_candidate() {
        let turned = |to: &str| A.replace("static int", to);
        assert_eq!(names(A, VOID, B), ["A.load"]);
        assert_eq!(names(A, &turned("static Optional<A>"), B), ["A.load"]);
        assert_eq!(names(A, &turned("java.util.Optional<A>"), B), ["A.load"]);
        let body = A.replace("return 1", "Optional<A> x = null; return 2");
        let javadoc = A.replace("    static", "    /** void Optional */\n    static");
        let comment = A.replace("int load", "int /* void */ load");
        let overload = VOID.replace("    static", "    void load(int x) {\n    }\n\n    static");
        let added = A.replace("    static", "    void other() {\n    }\n\n    static");
        for (what, old, a, b) in [
            ("a body edit", A, body.as_str(), B),
            ("a Javadoc change", A, &javadoc, B),
            ("a comment", A, &comment, B),
            ("a modifier", A, &turned("public static int"), B),
            ("int to long", A, &turned("static long"), B),
            ("OptionalInt", A, &turned("static OptionalInt"), B),
            ("void to int", VOID, A, B),
            ("an overload", A, &overload, B),
            ("another void method", A, &added, B),
            ("a void alone", A, VOID, ""),
            ("a call alone", A, A, B),
            ("a file without the name", A, VOID, "class B {\n}\n"),
        ] {
            assert!(names(old, a, b).is_empty(), "{what}");
        }
    }

    #[test]
    fn head_reads_only_what_is_before_the_name() {
        for (text, want) in [
            ("void f() { Optional g; }", "void"),
            (
                "public static Optional < A >f ()",
                "public static Optional < A >",
            ),
            (
                "/** void f() { */ @S(\"void f(\") int // void\n f(Optional<A> a);",
                "@ S int",
            ),
            ("@S({\"a\\\"\", \")\"}) @T int f() {", "@ S @ T int"),
            ("int g() { f(); }", ""),
            ("int f", ""),
            ("/* never closed", ""),
            ("\"never closed", ""),
        ] {
            assert_eq!(head(text, "f").join(" "), want, "{text}");
        }
    }
}
