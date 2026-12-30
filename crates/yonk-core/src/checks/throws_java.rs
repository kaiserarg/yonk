//! Part of check 1, [`FindingKind::BrokenReference`]: one side makes a Java
//! method or constructor throw a checked exception, the other adds a call that
//! neither catches nor declares it. Git merges this cleanly, but the result
//! does not compile (`unreported exception X; must be caught or declared to be
//! thrown`). The same for the reverse: one side drops the exception, the other
//! adds a `catch` or an override that needs it (see below).
//!
//! # What counts
//!
//! A method `m` of a top-level class or interface `K`, the only `m` there in
//! every version, or the only constructor of such a class, whose `throws` one
//! side changed and the merge kept. An exception is new when it is checked and
//! no exception thrown before is one of its parents. A call counts when it has
//! as many arguments and is one of:
//!
//! - `k.m(..)` or `this.k.m(..)`, where `k` is a parameter, local, `for`
//!   variable or own field written with the type `K`;
//! - `K.m(..)`, where `m` is static and no variable `K` may be in scope;
//! - `new K(..).m(..)`, where `K` is a class that is not abstract;
//! - a bare `m(..)` right in a method or constructor of `K`, not in a type
//!   inside it, and for an instance method not from a static context;
//! - `new K(..)` itself, for the constructor of a class that is not abstract;
//! - `super(..)` in a constructor of a class that `extends K`, also the
//!   `super()` Java adds to a constructor without one and to a class without a
//!   constructor. No `try` can surround it, so only the `throws` of the
//!   constructor handles it.
//!
//! A finding needs such a call that the other side added to a method or
//! constructor, or a call of a method to the initializer of a field, and that
//! nothing around it handles in the merged text. Nothing can declare what a field initializer
//! throws, so a call right in one of a `static` field, or of a constant of an
//! interface, always counts. One of an instance field counts only when its
//! class declares no constructor and has no Lombok annotation that may add one:
//! the `throws` of a constructor may allow the exception. A field of an
//! anonymous or local class does not count, nor a call in a lambda or in a
//! class inside the initializer. Nor does a `void` method whose call is the
//! whole value of the field: that never compiled.
//!
//! The finding can reject a clean entity merge, so anything unclear is left
//! out: an exception whose parents neither the merge nor [`JDK`] shows; a name
//! that may mean another type (declared twice, a type parameter, imported from
//! elsewhere, or in a type with a supertype not seen, whose member types are
//! in scope); overloads, also those a supertype or Lombok may add; a call in an
//! initializer block, in an anonymous or local class, or in a lambda other than those
//! below; the constructor of a class with a Lombok annotation that may add
//! others; a `finally` that may drop the exception; an annotation such as `@SneakyThrows` on the caller. Nothing
//! is reported when the side that changed `throws` already has a call that
//! ignores the exception: it was broken before the merge.
//!
//! A type in another file is found as in the `override_java` module. Two files
//! without a package see each other when they are in the same directory.
//!
//! # A lambda or method reference
//!
//! The method of `Runnable` and of every interface of `java.util.function`
//! ([`FUNCTIONAL`]) declares no exception. So one side makes `m` throw, and the
//! other adds one of these for such an interface:
//!
//! - a lambda with a call in one of the forms above that nothing inside the
//!   lambda catches (`Runnable r = () -> K.m();`);
//! - a method reference `K::m`, `k::m`, `this.k::m` or `new K(..)::m`.
//!
//! What is around the lambda or reference does not matter: a `try` or the
//! `throws` of the method there does not handle what runs later. The interface
//! must be certain: the lambda or reference is the whole initial value of a
//! local variable written with that type, or what a `return` gives in a method
//! that returns it, and the name means the JDK's. Any other interface, such as
//! `Callable` or one of the project, may declare the exception. Of nested
//! lambdas the innermost decides.
//!
//! # A dropped exception
//!
//! One side drops a checked exception `E` from the `throws` of such a method
//! or constructor, and the other adds code that needs it:
//!
//! - a `catch` of `E` on a plain `try` whose body has calls of the method, in
//!   one of the forms above, and nothing else that may throw (`exception E is
//!   never thrown in body of corresponding try statement`);
//! - an `@Override` of the method that declares `E` (`overridden method does
//!   not throw E`).
//!
//! `E` is the type the `catch` or the override names. The `throws` before must
//! allow it, and the merged one must not: a `catch` needs `E`, a parent or a
//! subclass of it there, an override `E` or a parent.
//!
//! The rules for doubt above hold here too. Besides, a `catch` is left out for
//! `Exception`, `Throwable` and unchecked exceptions, and when the body of the
//! `try` has any other call or `new`, a `throw`, a nested `try`, a lambda, a
//! method reference or a class. An override is left out when the merge does
//! not show every supertype of its class (only `Serializable` and `Cloneable`
//! are known to have no methods), when more than one of them declares a method
//! of the name, and for a method `Object` has with a `throws` or that is
//! static or private.
//!
//! # Known misses
//!
//! Inherited calls, a bare call in a nested class of a method of
//! the class around it, `this.m()`, `this(..)`, `new K() { .. }`,
//! `new p.K()`, `extends p.K`, the `super(..)` of a local or anonymous class or
//! to a private constructor from a class nested in `K`, `var`,
//! `(new K()).m()`, `p.K.m()`, `new p.K().m()`, and `K.m()` in a file with an
//! `import static a.B.*`, which may bring a variable `K`, and a `new K(..)` in
//! the initializer of a field. A class of the
//! package that the merge does not show and that has the name of a JDK
//! exception is taken for the JDK's.
//!
//! For lambdas and method references also: one that is an argument, a field's
//! value, assigned, cast, in parentheses or in a `?:`; one in an initializer;
//! `this::m`, `K::new`, and `K::m` of an instance method; a generic interface
//! written with its package (`java.util.function.Supplier<T>`); and JDK
//! interfaces outside [`FUNCTIONAL`], such as `Comparator`. A `Runnable` or
//! `Supplier` of the package that the merge does not show is taken for the
//! JDK's, as for exceptions.
//!
//! For a dropped exception also: a `try` with a second call or `new`, even of
//! something known to throw nothing; nested `try`s and `try` with resources;
//! lambdas and method references; an override without `@Override`, or in an
//! anonymous or local class.
//!
//! # Cost
//!
//! Nothing but a look at the entities' headers unless a side added to the
//! `throws` of a Java method or constructor and the other changed a Java file
//! that has its name, or a side dropped from it and the other changed a file
//! that has the name and `catch` or `throws`. Then one walk of each Java file
//! of the merged text, and of the input versions only when the merged text has
//! a call that ignores the exception, or a `catch` or override that needs it.

use super::{FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// JDK exceptions: package, name, full name of the parent.
#[rustfmt::skip]
const JDK: &[(&str, &str, &str)] = &[
    ("java.lang", "Throwable", ""),
    ("java.lang", "Exception", "java.lang.Throwable"),
    ("java.lang", "Error", "java.lang.Throwable"),
    ("java.lang", "RuntimeException", "java.lang.Exception"),
    // Checked.
    ("java.lang", "InterruptedException", "java.lang.Exception"),
    ("java.lang", "CloneNotSupportedException", "java.lang.Exception"),
    ("java.lang", "ReflectiveOperationException", "java.lang.Exception"),
    ("java.lang", "ClassNotFoundException", "java.lang.ReflectiveOperationException"),
    ("java.lang", "IllegalAccessException", "java.lang.ReflectiveOperationException"),
    ("java.lang", "InstantiationException", "java.lang.ReflectiveOperationException"),
    ("java.lang", "NoSuchFieldException", "java.lang.ReflectiveOperationException"),
    ("java.lang", "NoSuchMethodException", "java.lang.ReflectiveOperationException"),
    ("java.lang.reflect", "InvocationTargetException", "java.lang.ReflectiveOperationException"),
    ("java.io", "IOException", "java.lang.Exception"),
    ("java.io", "EOFException", "java.io.IOException"),
    ("java.io", "FileNotFoundException", "java.io.IOException"),
    ("java.io", "InterruptedIOException", "java.io.IOException"),
    ("java.io", "UnsupportedEncodingException", "java.io.IOException"),
    ("java.io", "ObjectStreamException", "java.io.IOException"),
    ("java.io", "NotSerializableException", "java.io.ObjectStreamException"),
    ("java.io", "InvalidObjectException", "java.io.ObjectStreamException"),
    ("java.nio.charset", "CharacterCodingException", "java.io.IOException"),
    ("java.nio.file", "FileSystemException", "java.io.IOException"),
    ("java.nio.file", "NoSuchFileException", "java.nio.file.FileSystemException"),
    ("java.nio.file", "FileAlreadyExistsException", "java.nio.file.FileSystemException"),
    ("java.nio.file", "AccessDeniedException", "java.nio.file.FileSystemException"),
    ("java.nio.file", "DirectoryNotEmptyException", "java.nio.file.FileSystemException"),
    ("java.net", "MalformedURLException", "java.io.IOException"),
    ("java.net", "UnknownHostException", "java.io.IOException"),
    ("java.net", "ProtocolException", "java.io.IOException"),
    ("java.net", "SocketException", "java.io.IOException"),
    ("java.net", "ConnectException", "java.net.SocketException"),
    ("java.net", "SocketTimeoutException", "java.io.InterruptedIOException"),
    ("java.net", "URISyntaxException", "java.lang.Exception"),
    ("java.net.http", "HttpTimeoutException", "java.io.IOException"),
    ("javax.net.ssl", "SSLException", "java.io.IOException"),
    ("java.util.zip", "ZipException", "java.io.IOException"),
    ("java.sql", "SQLException", "java.lang.Exception"),
    ("java.text", "ParseException", "java.lang.Exception"),
    ("java.util.concurrent", "TimeoutException", "java.lang.Exception"),
    ("java.util.concurrent", "ExecutionException", "java.lang.Exception"),
    ("java.util.concurrent", "BrokenBarrierException", "java.lang.Exception"),
    ("java.security", "GeneralSecurityException", "java.lang.Exception"),
    ("java.security", "NoSuchAlgorithmException", "java.security.GeneralSecurityException"),
    ("java.security", "KeyStoreException", "java.security.GeneralSecurityException"),
    ("java.security", "SignatureException", "java.security.GeneralSecurityException"),
    ("java.security", "KeyException", "java.security.GeneralSecurityException"),
    ("java.security", "InvalidKeyException", "java.security.KeyException"),
    ("java.security.cert", "CertificateException", "java.security.GeneralSecurityException"),
    ("java.security.spec", "InvalidKeySpecException", "java.security.GeneralSecurityException"),
    // Unchecked.
    ("java.lang", "IllegalArgumentException", "java.lang.RuntimeException"),
    ("java.lang", "NumberFormatException", "java.lang.IllegalArgumentException"),
    ("java.lang", "IllegalStateException", "java.lang.RuntimeException"),
    ("java.lang", "NullPointerException", "java.lang.RuntimeException"),
    ("java.lang", "UnsupportedOperationException", "java.lang.RuntimeException"),
    ("java.lang", "IndexOutOfBoundsException", "java.lang.RuntimeException"),
    ("java.lang", "ArrayIndexOutOfBoundsException", "java.lang.IndexOutOfBoundsException"),
    ("java.lang", "StringIndexOutOfBoundsException", "java.lang.IndexOutOfBoundsException"),
    ("java.lang", "ClassCastException", "java.lang.RuntimeException"),
    ("java.lang", "ArithmeticException", "java.lang.RuntimeException"),
    ("java.lang", "SecurityException", "java.lang.RuntimeException"),
    ("java.lang", "AssertionError", "java.lang.Error"),
    ("java.lang", "LinkageError", "java.lang.Error"),
    ("java.lang", "VirtualMachineError", "java.lang.Error"),
    ("java.lang", "OutOfMemoryError", "java.lang.VirtualMachineError"),
    ("java.lang", "StackOverflowError", "java.lang.VirtualMachineError"),
    ("java.io", "UncheckedIOException", "java.lang.RuntimeException"),
    ("java.util", "NoSuchElementException", "java.lang.RuntimeException"),
    ("java.util", "InputMismatchException", "java.util.NoSuchElementException"),
    ("java.util", "ConcurrentModificationException", "java.lang.RuntimeException"),
    ("java.util", "MissingResourceException", "java.lang.RuntimeException"),
    ("java.util.concurrent", "CancellationException", "java.lang.IllegalStateException"),
    ("java.util.concurrent", "CompletionException", "java.lang.RuntimeException"),
    ("java.util.concurrent", "RejectedExecutionException", "java.lang.RuntimeException"),
    ("java.time", "DateTimeException", "java.lang.RuntimeException"),
    ("java.time.format", "DateTimeParseException", "java.time.DateTimeException"),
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

/// JDK functional interfaces whose method declares no exception: package, name,
/// how many parameters the method has.
#[rustfmt::skip]
const FUNCTIONAL: &[(&str, &str, usize)] = &[
    ("java.lang", "Runnable", 0),
    ("java.util.function", "BooleanSupplier", 0),
    ("java.util.function", "DoubleSupplier", 0),
    ("java.util.function", "IntSupplier", 0),
    ("java.util.function", "LongSupplier", 0),
    ("java.util.function", "Supplier", 0),
    ("java.util.function", "Consumer", 1),
    ("java.util.function", "DoubleConsumer", 1),
    ("java.util.function", "DoubleFunction", 1),
    ("java.util.function", "DoublePredicate", 1),
    ("java.util.function", "DoubleToIntFunction", 1),
    ("java.util.function", "DoubleToLongFunction", 1),
    ("java.util.function", "DoubleUnaryOperator", 1),
    ("java.util.function", "Function", 1),
    ("java.util.function", "IntConsumer", 1),
    ("java.util.function", "IntFunction", 1),
    ("java.util.function", "IntPredicate", 1),
    ("java.util.function", "IntToDoubleFunction", 1),
    ("java.util.function", "IntToLongFunction", 1),
    ("java.util.function", "IntUnaryOperator", 1),
    ("java.util.function", "LongConsumer", 1),
    ("java.util.function", "LongFunction", 1),
    ("java.util.function", "LongPredicate", 1),
    ("java.util.function", "LongToDoubleFunction", 1),
    ("java.util.function", "LongToIntFunction", 1),
    ("java.util.function", "LongUnaryOperator", 1),
    ("java.util.function", "Predicate", 1),
    ("java.util.function", "ToDoubleFunction", 1),
    ("java.util.function", "ToIntFunction", 1),
    ("java.util.function", "ToLongFunction", 1),
    ("java.util.function", "UnaryOperator", 1),
    ("java.util.function", "BiConsumer", 2),
    ("java.util.function", "BiFunction", 2),
    ("java.util.function", "BiPredicate", 2),
    ("java.util.function", "BinaryOperator", 2),
    ("java.util.function", "DoubleBinaryOperator", 2),
    ("java.util.function", "IntBinaryOperator", 2),
    ("java.util.function", "LongBinaryOperator", 2),
    ("java.util.function", "ObjDoubleConsumer", 2),
    ("java.util.function", "ObjIntConsumer", 2),
    ("java.util.function", "ObjLongConsumer", 2),
    ("java.util.function", "ToDoubleBiFunction", 2),
    ("java.util.function", "ToIntBiFunction", 2),
    ("java.util.function", "ToLongBiFunction", 2),
];

/// Annotations on a caller that leave its checked exceptions alone.
const HARMLESS: &[&str] = &[
    "Override",
    "Deprecated",
    "SuppressWarnings",
    "SafeVarargs",
    "Test",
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

/// A method or constructor whose `throws` one side changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Candidate<'f> {
    file: usize,
    class: &'f str,
    /// The name of the class for a constructor.
    method: &'f str,
    /// The side that changed it.
    side: MergeSide,
}

/// An exception's full name and those of its parents, itself first.
type Chain = Vec<String>;

/// A caller: the file, its type with the types around it, its name.
type Caller = (usize, String, String);

/// What of a candidate the merged text ignores: whether it is a constructor,
/// and each checked exception with the calls that ignore it.
type Ignored = (bool, Vec<(Chain, Calls)>);

/// The calls of each caller, by how they are used.
type Calls = BTreeMap<(Caller, Use), Count>;

/// How a method is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
    /// A call that the caller itself runs, or one in an unclear lambda.
    Call,
    /// A call in a lambda for one of [`FUNCTIONAL`].
    Lambda,
    /// A method reference for one of [`FUNCTIONAL`].
    Reference,
    /// A subclass constructor's `super(..)`, written or implicit.
    Super,
    /// A call right in the initializer of a field. The caller is the field.
    Field,
}

/// How many calls there are, and how many of them surely ignore an exception.
#[derive(Debug, Clone, Copy, Default)]
struct Count {
    total: usize,
    ignoring: usize,
    /// The first line that ignores it in a lambda or method reference, and the
    /// interface that is for.
    first: Option<(usize, &'static str)>,
}

/// By file and use: the simple names of the new exceptions ignored there, and
/// [`Count::first`].
type Broken = BTreeMap<(usize, Use), (BTreeSet<String>, Option<(usize, &'static str)>)>;

/// Code that needs an exception its method may no longer throw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// A `catch` around calls of the method.
    Catch,
    /// An `@Override` of the method that declares it.
    Override,
}

impl Form {
    /// Whether the `throws` entry with the parents `entry` allows this form
    /// for the exception with the parents `chain`.
    fn allows(self, chain: &[String], entry: &[String]) -> bool {
        let has = |chain: &[String], of: &[String]| of.first().is_some_and(|e| chain.contains(e));
        has(chain, entry) || (self == Form::Catch && has(entry, chain))
    }
}

/// The places of a [`Form`], by caller or overriding method and by exception:
/// how many there are, and how many surely need the exception.
type Sites = BTreeMap<(Caller, Chain), (usize, usize)>;

/// By file: the simple names of the exceptions dropped, and of those needed.
type Unthrown = BTreeMap<usize, (BTreeSet<String>, BTreeSet<String>)>;

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], opaque: &[&str], out: &mut Vec<Finding>) {
    let files: Vec<&FileAnalysis> = files.iter().filter(|f| f.lang.name() == "java").collect();
    let (candidates, dropped) = (candidates(&files), dropped(&files));
    if candidates.is_empty() && dropped.is_empty() {
        return;
    }
    let both = candidates.iter().chain(&dropped);
    let names: HashSet<&str> = both.map(|c| c.method).collect();
    let version = |v: usize| Version::new(&files, opaque, &names, v);
    let Some(merged) = version(MERGED) else {
        return;
    };
    let mut ignored: Vec<(Candidate, Ignored)> = Vec::new();
    for c in candidates {
        let Some(target) = merged.target(&c) else {
            continue;
        };
        let bad: Vec<(Chain, Calls)> = target
            .method
            .throws
            .iter()
            .filter_map(|e| merged.chain(e.as_ref()?))
            .filter(|chain| is_checked(chain))
            .map(|chain| {
                let calls = merged.calls(&target, &chain);
                (chain, calls)
            })
            .filter(|(_, calls)| calls.values().any(|n| n.ignoring > 0))
            .collect();
        if !bad.is_empty() {
            ignored.push((c, (target.method.is_constructor, bad)));
        }
    }
    let mut needing: Vec<(Candidate, bool, Form, Sites)> = Vec::new();
    for c in dropped {
        let Some(target) = merged.target(&c) else {
            continue;
        };
        let Some(thrown) = merged.thrown(target.method) else {
            continue;
        };
        for form in [Form::Catch, Form::Override] {
            let mut sites = merged.sites(form, &target);
            sites.retain(|(_, chain), n| n.1 > 0 && !thrown.iter().any(|e| form.allows(chain, e)));
            if !sites.is_empty() {
                needing.push((c, target.method.is_constructor, form, sites));
            }
        }
    }
    if ignored.is_empty() && needing.is_empty() {
        return;
    }
    let (Some(base), Some(ours), Some(theirs)) = (version(BASE), version(OURS), version(THEIRS))
    else {
        return;
    };
    let versions = |c: &Candidate| match c.side {
        MergeSide::Ours => [&base, &ours, &theirs, &merged],
        MergeSide::Theirs => [&base, &theirs, &ours, &merged],
    };
    for (c, (is_constructor, bad)) in ignored {
        let found = broken(&c, bad, versions(&c));
        for ((file, using), (exceptions, first)) in found.unwrap_or_default() {
            let (what, call) = if is_constructor {
                (
                    format!("the constructor of `{}`", c.class),
                    format!("`new {}(..)`", c.class),
                )
            } else {
                (format!("`{}.{}`", c.class, c.method), "call".to_string())
            };
            let it = if exceptions.len() == 1 {
                "it"
            } else {
                "any of them"
            };
            let added = match (using, first) {
                (Use::Lambda, Some((line, name))) => format!(
                    "a lambda for `{name}` that calls it and does not catch {it} (line {line})"
                ),
                (Use::Reference, Some((line, name))) => format!(
                    "a method reference to it for `{name}`, which may not throw {it} (line {line})"
                ),
                (Use::Super, _) => format!(
                    "a `super(..)` call, written or implicit, in a constructor that does not \
                     declare {it}"
                ),
                (Use::Field, _) => {
                    format!("a field initializer with a {call} that does not catch {it}")
                }
                _ => format!("a {call} that neither catches nor declares {it}"),
            };
            out.push(Finding {
                path: files.get(file).and_then(|f| f.path).map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: c.method.to_string(),
                side: Some(c.side),
                message: format!(
                    "{} made {what} throw {}, but {} added {added}",
                    c.side.name(),
                    quote(&exceptions),
                    c.side.other().name(),
                ),
            });
        }
    }
    for (c, is_constructor, form, sites) in needing {
        let found = unthrown(&c, form, sites, versions(&c));
        for (file, (entries, needed)) in found.unwrap_or_default() {
            let what = if is_constructor {
                format!("the constructor of `{}`", c.class)
            } else {
                format!("`{}.{}`", c.class, c.method)
            };
            let added = match form {
                Form::Catch => format!(
                    "a `catch` of {} around a call of it, and nothing else in the `try` throws {}",
                    quote(&needed),
                    if needed.len() == 1 {
                        "it"
                    } else {
                        "any of them"
                    },
                ),
                Form::Override => format!("an `@Override` of it that throws {}", quote(&needed)),
            };
            out.push(Finding {
                path: files.get(file).and_then(|f| f.path).map(str::to_string),
                kind: FindingKind::BrokenReference,
                symbol: c.method.to_string(),
                side: Some(c.side),
                message: format!(
                    "{} dropped {} from the `throws` of {what}, but {} added {added}",
                    c.side.name(),
                    quote(&entries),
                    c.side.other().name(),
                ),
            });
        }
    }
}

/// The names in backticks, with commas.
fn quote(names: &BTreeSet<String>) -> String {
    let names: Vec<String> = names.iter().map(|e| format!("`{e}`")).collect();
    names.join(", ")
}

/// The name of the exception itself, without its package.
fn simple_name(chain: &[String]) -> Option<String> {
    let name = chain.first()?;
    Some(name.rsplit('.').next().unwrap_or(name).to_string())
}

/// The candidate in base, on the side that changed its `throws`, on the other
/// side and merged. `None` when they are not the same method, or when the
/// other side or the merge did not keep the `throws`.
fn targets<'v, 'a>(
    c: &Candidate,
    [base, thrower, caller, merged]: [&'v Version<'a, '_>; 4],
) -> Option<[Target<'v, 'a>; 4]> {
    let targets = [
        base.target(c)?,
        thrower.target(c)?,
        caller.target(c)?,
        merged.target(c)?,
    ];
    let [in_base, in_thrower, in_caller, in_merged] = &targets;
    let is_other = |m: &Method| {
        m.argc != in_base.method.argc || m.is_constructor != in_base.method.is_constructor
    };
    let kept = !targets.iter().any(|t| is_other(t.method))
        && in_caller.method.same_throws(in_base.method)
        && in_merged.method.same_throws(in_thrower.method);
    kept.then_some(targets)
}

/// The files where the other side added a `catch` or override that needs an
/// exception the candidate dropped, with the simple names of what was dropped
/// and of what is needed. `sites` holds those of the merged text. `None` when
/// unclear.
fn unthrown(c: &Candidate, form: Form, sites: Sites, versions: [&Version; 4]) -> Option<Unthrown> {
    let [in_base, in_thrower, in_caller, _] = targets(c, versions)?;
    let [base, thrower, caller, _] = versions;
    let old = base.thrown(in_base.method)?;
    let before = base.sites(form, &in_base);
    let added = caller.sites(form, &in_caller);
    let own = thrower.sites(form, &in_thrower);
    let mut out = Unthrown::new();
    for key in sites.into_keys() {
        let (at, chain) = &key;
        let mut entries = old.iter().filter(|e| form.allows(chain, e)).peekable();
        if entries.peek().is_none() {
            continue;
        }
        // It was broken before the merge.
        if own.iter().any(|((_, e), n)| e == chain && n.1 > 0) {
            return None;
        }
        let count = |sites: &Sites| sites.get(&key).copied().unwrap_or_default();
        let (was, now) = (count(&before), count(&added));
        if now.0 <= was.0 || now.1 <= was.1 {
            continue;
        }
        let (dropped, needed) = out.entry(at.0).or_default();
        dropped.extend(entries.filter_map(|e| simple_name(e)));
        needed.extend(simple_name(chain));
    }
    Some(out)
}

/// The files where `caller` added a call that ignores a new exception of the
/// candidate, by use, with the simple names of those exceptions. `bad` holds the
/// exceptions that merged calls ignore, and those calls. `None` when unclear.
fn broken(c: &Candidate, bad: Vec<(Chain, Calls)>, versions: [&Version; 4]) -> Option<Broken> {
    let [in_base, in_thrower, in_caller, _] = &targets(c, versions)?;
    let [base, thrower, caller, _] = versions;
    let old = base.thrown(in_base.method)?;
    // Calls that ignored an exception before the merge.
    let old_calls: Vec<Calls> = old
        .iter()
        .filter(|chain| is_checked(chain))
        .map(|chain| caller.calls(in_caller, chain))
        .collect();
    let mut out = Broken::new();
    for (chain, merged_calls) in bad {
        let is_new = !old
            .iter()
            .any(|o| o.first().is_some_and(|name| chain.contains(name)));
        if !is_new {
            continue;
        }
        if thrower
            .calls(in_thrower, &chain)
            .values()
            .any(|n| n.ignoring > 0)
        {
            return None;
        }
        let before = base.calls(in_base, &chain);
        let added = caller.calls(in_caller, &chain);
        for (key, n) in merged_calls {
            let count = |calls: &Calls| calls.get(&key).copied().unwrap_or_default();
            let (was, now) = (count(&before), count(&added));
            if n.ignoring == 0
                || now.total <= was.total
                || now.ignoring <= was.ignoring
                || old_calls.iter().any(|calls| count(calls).ignoring > 0)
            {
                continue;
            }
            let simple = simple_name(&chain)?;
            let ((file, ..), using) = key;
            let (exceptions, first) = out.entry((file, using)).or_default();
            exceptions.insert(simple);
            *first = first.iter().copied().chain(n.first).min();
        }
    }
    Some(out)
}

/// Whether the exception with these parents must be caught or declared.
fn is_checked(chain: &[String]) -> bool {
    !chain
        .iter()
        .any(|e| e == "java.lang.RuntimeException" || e == "java.lang.Error")
}

/// The methods and constructors to whose `throws` one side added, when the
/// other side left it alone and changed a file that has the name. Reads no
/// tree.
fn candidates<'f>(files: &[&'f FileAnalysis]) -> Vec<Candidate<'f>> {
    changed(files, false)
}

/// As [`candidates`], but one side dropped from the `throws`, and the file the
/// other changed also has a `catch` or `throws`.
fn dropped<'f>(files: &[&'f FileAnalysis]) -> Vec<Candidate<'f>> {
    changed(files, true)
}

/// [`dropped`] or [`candidates`].
fn changed<'f>(files: &[&'f FileAnalysis], drops: bool) -> Vec<Candidate<'f>> {
    let mut out = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (s, o) = (side.version(), side.other().version());
        let texts: Vec<&str> = files
            .iter()
            .filter(|f| f.src[o] != f.src[BASE])
            .map(|f| f.src[o])
            .filter(|text| !drops || text.contains("catch") || text.contains("throws"))
            .collect();
        if texts.is_empty() {
            continue;
        }
        for (file, f) in files.iter().enumerate() {
            // The version with the longer list.
            let full = if drops { BASE } else { s };
            if f.src[s] == f.src[BASE] || !f.src[full].contains("throws") {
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
                let longer = if drops { *old } else { new };
                if new == *old || !longer.contains("throws") {
                    continue;
                }
                let (new, old) = (throws_text(new), throws_text(old));
                let differs = if drops {
                    adds(&old, &new)
                } else {
                    adds(&new, &old)
                };
                if !differs || throws_text(kept) != old {
                    continue;
                }
                if texts.iter().any(|text| text.contains(method)) {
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

/// Whether the `throws` list `new` has a type that `old` lacks.
fn adds(new: &str, old: &str) -> bool {
    let old: HashSet<&str> = old.split(',').collect();
    new.split(',').any(|e| !e.is_empty() && !old.contains(e))
}

/// What follows `throws` in the header of the method `text` declares, without
/// spaces and comments; empty without a `throws`. Only a first look: the
/// syntax trees decide.
fn throws_text(text: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    let mut found = false;
    let mut depth = 0usize;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let after = rest.get(c.len_utf8()..).unwrap_or("");
        let skip = match c {
            '/' if after.starts_with('/') => Some(rest.find('\n').unwrap_or(rest.len())),
            '/' if after.starts_with('*') => {
                let end = rest.get(2..).and_then(|r| r.find("*/"));
                Some(end.map_or(rest.len(), |i| i + 4))
            }
            '"' | '\'' => Some(1 + quoted(after, c)),
            _ => None,
        };
        rest = match skip {
            Some(n) => rest.get(n..).unwrap_or(""),
            None => after,
        };
        if skip.is_none() && (c.is_alphanumeric() || matches!(c, '_' | '$')) {
            word.push(c);
            if found {
                out.push(c);
            }
            continue;
        }
        found |= depth == 0 && word == "throws";
        word.clear();
        match c {
            _ if skip.is_some() => {}
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '{' | ';' if depth == 0 => break,
            _ if found && !c.is_whitespace() => out.push(c),
            _ => {}
        }
    }
    out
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

/// A method or constructor.
struct Method<'a> {
    name: &'a str,
    is_constructor: bool,
    argc: usize,
    varargs: bool,
    is_static: bool,
    is_private: bool,
    /// It is `public` or `protected`: a subclass in any package can call it.
    is_open: bool,
    /// It has the annotation `@Override`.
    is_override: bool,
    is_void: bool,
    /// `None` for a form not read.
    throws: Vec<Option<TypeRef<'a>>>,
}

impl Method<'_> {
    /// Whether both declare the same exceptions, all of them read.
    fn same_throws(&self, other: &Method) -> bool {
        self.throws.len() == other.throws.len()
            && self
                .throws
                .iter()
                .zip(&other.throws)
                .all(|pair| matches!(pair, (Some(a), Some(b)) if a.text == b.text))
    }
}

/// A method or constructor that throws, and its type's index.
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
    /// Nothing: it is the `super(..)` of a subclass of `K`.
    Super,
}

/// The functional interface a lambda or method reference is for.
struct Asked<'a> {
    ty: TypeRef<'a>,
    /// The entry of [`FUNCTIONAL`] that has its name.
    package: &'static str,
    name: &'static str,
}

/// A call of a method or constructor with a candidate's name, or a method
/// reference to one.
struct Call<'a> {
    file: usize,
    /// The type of the caller.
    ty: usize,
    caller: &'a str,
    name: &'a str,
    argc: usize,
    on: On,
    using: Use,
    /// Of the innermost lambda around it or of the reference, if known. Always
    /// there unless `using` is [`Use::Call`], [`Use::Super`] or [`Use::Field`].
    asked: Option<Asked<'a>>,
    line: usize,
    /// It has no `this`: in a static method, or in the arguments of
    /// `this(..)` or `super(..)`.
    static_context: bool,
    /// The type it is called on, or that a constructor makes.
    receiver: TypeRef<'a>,
    /// Every type caught around it or declared by the caller, or only those
    /// caught inside the lambda when `asked` is known.
    handled: Vec<TypeRef<'a>>,
    /// Something around it is not read: it may handle any exception.
    unclear: bool,
    /// The innermost [`Try`] whose body it is in.
    guard: Option<usize>,
    /// It is the whole value of a field.
    is_value: bool,
}

/// A `try` without resources.
struct Try<'a> {
    /// The types its `catch` clauses name; `None` for a form not read.
    caught: Vec<Option<TypeRef<'a>>>,
    /// How many calls and `new` its body has.
    parts: usize,
    /// Its body has something else that may throw, or that hides a call.
    unclear: bool,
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
    tries: Vec<Try<'a>>,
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
            tries: Vec::new(),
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

    /// The candidate's method or constructor, if no call can mean another one.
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
        // Constructors are not inherited.
        let hidden = if method.is_constructor {
            ty.generates_constructors
        } else {
            method.argc > 0
                && (ty.superclass.is_some()
                    || !ty.interfaces.is_empty()
                    || ty.delegates
                    || matches!(c.method, "equals" | "wait"))
        };
        (alone && !hidden).then_some(Target { ty: t, method })
    }

    /// The calls of `target` by caller, and how many of them surely ignore
    /// the exception with these parents.
    fn calls(&self, target: &Target, chain: &[String]) -> Calls {
        let mut out = Calls::new();
        for call in self.calls_of(target) {
            let throws_nothing = call.asked.as_ref().map_or(true, |a| {
                self.is_jdk(&a.ty, a.package, a.name) && self.shows_supertypes(a.ty.within)
            });
            let ignores = !call.unclear
                && throws_nothing
                && call.handled.iter().all(|h| {
                    let caught = self.chain(h);
                    let caught = caught.as_ref().and_then(|c| c.first());
                    caught.is_some_and(|name| !chain.contains(name))
                });
            let count = out.entry((self.caller(call), call.using)).or_default();
            count.total += 1;
            if ignores {
                count.ignoring += 1;
                let here = call.asked.as_ref().map(|a| (call.line, a.name));
                count.first = count.first.into_iter().chain(here).min();
            }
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

    /// The exceptions `method` declares; `None` if one is unclear.
    fn thrown(&self, method: &Method<'a>) -> Option<Vec<Chain>> {
        let throws = method.throws.iter();
        throws.map(|e| self.chain(e.as_ref()?)).collect()
    }

    /// The code of this form that needs an exception of `target`.
    fn sites(&self, form: Form, target: &Target<'_, 'a>) -> Sites {
        match form {
            Form::Catch => self.catches(target),
            Form::Override => self.overrides(target),
        }
    }

    /// The `catch` clauses around calls of `target`. Sure are those of a `try`
    /// that does nothing else that may throw.
    fn catches(&self, target: &Target<'_, 'a>) -> Sites {
        // By `try`: a call in it, how many there are, whether one is unclear.
        let mut guarded: BTreeMap<usize, (&Call, usize, bool)> = BTreeMap::new();
        for call in self.calls_of(target) {
            // It calls nothing in the `try`.
            if call.using == Use::Reference {
                continue;
            }
            if let Some(guard) = call.guard {
                let entry = guarded.entry(guard).or_insert((call, 0, false));
                entry.1 += 1;
                entry.2 |= call.unclear || call.using == Use::Lambda;
            }
        }
        let mut out = Sites::new();
        for (guard, (call, n, unclear)) in guarded {
            let Some(around) = self.tries.get(guard) else {
                continue;
            };
            let sure = n == around.parts && !around.unclear && !unclear;
            for ty in around.caught.iter().flatten() {
                let Some(chain) = self.chain(ty).filter(|chain| is_checked(chain)) else {
                    continue;
                };
                // Java allows these around anything.
                let any = ["java.lang.Exception", "java.lang.Throwable"];
                if chain.first().is_some_and(|e| any.contains(&e.as_str())) {
                    continue;
                }
                let count = out.entry((self.caller(call), chain)).or_default();
                count.0 += 1;
                count.1 += usize::from(sure);
            }
        }
        out
    }

    /// The checked exceptions that overrides of `target` declare.
    fn overrides(&self, target: &Target<'_, 'a>) -> Sites {
        let mut out = Sites::new();
        let method = target.method;
        if method.is_static
            || method.is_private
            || method.is_constructor
            || matches!(method.name, "clone" | "finalize" | "equals" | "wait")
        {
            return out;
        }
        for (t, ty) in self.types.iter().enumerate() {
            if t == target.ty || !ty.named {
                continue;
            }
            let own = |m: &&Method| {
                m.is_override && !m.is_static && m.name == method.name && m.argc == method.argc
            };
            if !ty.methods.iter().any(|m| own(&m)) || self.inherits_only(t, target).is_none() {
                continue;
            }
            for e in ty.methods.iter().filter(own).flat_map(|m| &m.throws) {
                let Some(e) = e else {
                    continue;
                };
                let annotation = TypeRef {
                    text: "Override",
                    ..*e
                };
                if !self.is_jdk(&annotation, "java.lang", "Override") {
                    continue;
                }
                if let Some(chain) = self.chain(e).filter(|chain| is_checked(chain)) {
                    let key = (ty.file, self.path(t), method.name.to_string());
                    let count = out.entry((key, chain)).or_default();
                    count.0 += 1;
                    count.1 += 1;
                }
            }
        }
        out
    }

    /// `Some` if the merge shows every supertype of `t`, and `target` is the
    /// only method of its name in them.
    fn inherits_only(&self, t: usize, target: &Target) -> Option<()> {
        let mut todo = vec![t];
        let mut seen = HashSet::from([t]);
        let mut found = false;
        while let Some(next) = todo.pop() {
            let ty = self.types.get(next)?;
            if next == target.ty {
                found = true;
            } else if next != t && ty.methods.iter().any(|m| m.name == target.method.name) {
                return None;
            }
            if next != t && ty.delegates {
                return None;
            }
            for up in ty.superclass.iter().chain(&ty.interfaces) {
                let up = up.as_ref()?;
                if self.is_jdk(up, "java.io", "Serializable")
                    || self.is_jdk(up, "java.lang", "Cloneable")
                {
                    continue;
                }
                let up = self.resolve(up)?;
                if seen.insert(up) {
                    todo.push(up);
                }
            }
        }
        found.then_some(())
    }

    /// Whether `call` surely means `target`, whose type its receiver names,
    /// and was no error before the exception.
    fn compiles(&self, call: &Call, target: &Target) -> bool {
        let method = target.method;
        if call.is_value && method.is_void {
            return false;
        }
        // A method may have the name of a class.
        if method.is_constructor != matches!(call.on, On::Constructor | On::Super) {
            return false;
        }
        let Some(ty) = self.types.get(target.ty) else {
            return false;
        };
        // Java allows a reference to a static method only through its type.
        if call.using == Use::Reference && method.is_static && call.on != On::Type {
            return false;
        }
        let creates = ty.kind == Kind::Class && !ty.is_abstract;
        match call.on {
            On::Variable => true,
            On::Type => method.is_static && !self.may_be_variable(&call.receiver),
            On::New => creates,
            On::Bare => call.ty == target.ty && (method.is_static || !call.static_context),
            On::Constructor => creates && (!method.is_private || call.file == ty.file),
            // The superclass may be abstract.
            On::Super => {
                let package = |file: usize| self.files.get(file).map(|f| f.package);
                ty.kind == Kind::Class
                    && !method.is_private
                    && (method.is_open || package(call.file) == package(ty.file))
            }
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

    /// The full names of an exception and its parents; `None` when unclear.
    fn chain(&self, of: &TypeRef<'a>) -> Option<Chain> {
        let mut out = Chain::new();
        let mut seen = HashSet::new();
        let mut at = *of;
        loop {
            if let Some(full) = self.jdk(&at) {
                out.extend(jdk_parents(full));
                return Some(out);
            }
            let t = self.resolve(&at)?;
            let ty = self.types.get(t)?;
            if !ty.top_level || ty.kind != Kind::Class || !seen.insert(t) {
                return None;
            }
            out.push(match self.files.get(ty.file)?.package {
                Some(package) => format!("{package}.{}", ty.name),
                None => ty.name.to_string(),
            });
            at = ty.superclass??;
        }
    }

    /// The entry of [`JDK`] that a type means.
    fn jdk(&self, of: &TypeRef) -> Option<(&'static str, &'static str)> {
        let mut found = JDK
            .iter()
            .map(|&(package, name, _)| (package, name))
            .filter(|&(package, name)| self.is_jdk(of, package, name));
        let first = found.next()?;
        found.next().is_none().then_some(first)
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
        // The same for the bodies of `try`s.
        let mut guards: Vec<(usize, usize)> = Vec::new();
        walk_with_parents(tree, |node, parents| {
            while around.last().is_some_and(|a| node.start_byte() >= a.0) {
                around.pop();
            }
            let within = around.last().map(|a| a.1);
            let place = Place { src, file, within };
            let parent = parents.last().copied();
            while guards.last().is_some_and(|g| node.start_byte() >= g.0) {
                guards.pop();
            }
            if let Some(open) = guards.last().and_then(|g| self.tries.get_mut(g.1)) {
                open.add(node.kind());
            }
            if node.kind() == "try_statement" {
                if let Some(body) = node.child_by_field_name("body") {
                    guards.push((body.end_byte(), self.tries.len()));
                    self.tries.push(guard(node, &place));
                }
            }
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
                    let owner = within.and_then(|t| Some((t, self.types.get_mut(t)?)));
                    if let Some((t, ty)) = owner {
                        ty.methods.extend(method(node, &place));
                        if node.kind() == "constructor_declaration" {
                            let call = super_call(Some(node), names, &place, (t, ty));
                            self.calls.extend(call);
                        }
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
                "method_invocation" | "object_creation_expression" | "method_reference" => {
                    let owner = within.and_then(|t| Some((t, self.types.get(t)?)));
                    if let Some((t, ty)) = owner.filter(|(_, ty)| ty.named) {
                        let call = call(node, parents, names, &place, (t, ty), &mut callables);
                        self.calls.extend(call.map(|call| Call {
                            guard: guards.last().map(|g| g.1),
                            ..call
                        }));
                    }
                }
                _ => {}
            }
        });
        // Java gives a class without a constructor one that calls `super()`.
        let place = Place {
            src,
            file,
            within: None,
        };
        for (t, ty) in self.types.iter().enumerate() {
            if ty.file == file && !ty.methods.iter().any(|m| m.is_constructor) {
                let call = super_call(None, names, &place, (t, ty));
                self.calls.extend(call);
            }
        }
        // A field may be declared after the method that uses it.
        let types = &self.types;
        self.calls.retain_mut(|call| {
            // The place of an `extends` has no `within` in a top-level class.
            let known = call.receiver.within.is_some() || call.on == On::Super;
            if call.file != file || known {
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

/// The full names of a [`JDK`] exception and its parents.
fn jdk_parents((package, name): (&str, &str)) -> Chain {
    let mut out = vec![format!("{package}.{name}")];
    while let Some(last) = out.last() {
        let parent = JDK
            .iter()
            .find(|(p, n, _)| last.strip_prefix(p).and_then(|r| r.strip_prefix('.')) == Some(n))
            .map(|(_, _, parent)| *parent);
        match parent {
            // The length only bounds a mistake in the table.
            Some(parent) if !parent.is_empty() && out.len() < JDK.len() => {
                out.push(parent.to_string());
            }
            _ => break,
        }
    }
    out
}

/// Where a node is.
struct Place<'a> {
    src: &'a str,
    file: usize,
    within: Option<usize>,
}

impl<'a> Place<'a> {
    /// The type written at `node`: `T`, `a.b.T`, and with `generic` `T<..>`.
    fn type_ref(&self, node: Node, generic: bool) -> Option<TypeRef<'a>> {
        let node = match node.kind() {
            "generic_type" if generic => children(node)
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
        self.type_ref(node.child_by_field_name("type")?, true)
            // An unseen `within` marks a field not looked up yet.
            .filter(|ty| ty.within.is_some())
    }

    /// The types a `throws`, `superclass`, `type_list` or `catch_type` names.
    fn types(&self, list: Node, generic: bool) -> Vec<Option<TypeRef<'a>>> {
        children(list)
            .into_iter()
            .filter(|n| n.is_named())
            .map(|n| self.type_ref(n, generic))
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
            "superclass" => ty.superclass = Some(place.types(child, true).pop().flatten()),
            "super_interfaces" | "extends_interfaces" => {
                for list in children(child) {
                    if list.kind() == "type_list" {
                        ty.interfaces.extend(place.types(list, true));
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
        argc: params.len(),
        is_static: has_modifier(node, "static"),
        is_private: has_modifier(node, "private"),
        is_open: has_modifier(node, "public") || has_modifier(node, "protected"),
        is_void: node
            .child_by_field_name("type")
            .is_some_and(|t| t.kind() == "void_type"),
        is_override: children(node)
            .into_iter()
            .filter(|c| c.kind() == "modifiers")
            .flat_map(children)
            .filter(|a| a.kind() == "marker_annotation")
            .filter_map(|a| text(a.child_by_field_name("name")?, place.src))
            .any(|name| name == "Override"),
        varargs: params.iter().any(|p| p.kind() != "formal_parameter"),
        throws: children(node)
            .into_iter()
            .filter(|c| c.kind() == "throws")
            .flat_map(|c| place.types(c, false))
            .collect(),
    })
}

/// What was read of the callers and `finally` blocks around calls, by node:
/// one with many calls is read once.
#[derive(Default)]
struct Callables<'t, 'a> {
    binders: HashMap<usize, HashMap<&'a str, Vec<Binder<'t>>>>,
    /// Whether a `finally` may drop an exception.
    drops: HashMap<usize, bool>,
}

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

/// The interface that the lambda or method reference `node`, with the parents
/// `above`, is for, and how many parameters its method has. `None` unless the
/// place gives the type and it has the name of one of [`FUNCTIONAL`].
fn asked<'a>(node: Node, above: &[Node], place: &Place<'a>) -> Option<(Asked<'a>, usize)> {
    let mut up = above.iter().rev().copied();
    let parent = up.next()?;
    let ty = match parent.kind() {
        "variable_declarator" if parent.child_by_field_name("value") == Some(node) => {
            let declaration = up.next()?;
            (declaration.kind() == "local_variable_declaration").then_some(())?;
            place.variable(declaration, parent)?
        }
        "return_statement" => {
            let from = up.find(|n| {
                matches!(
                    n.kind(),
                    "lambda_expression" | "method_declaration" | "constructor_declaration"
                )
            })?;
            let plain = from.kind() == "method_declaration"
                && from.child_by_field_name("dimensions").is_none();
            plain.then_some(())?;
            place.type_ref(from.child_by_field_name("type")?, true)?
        }
        _ => return None,
    };
    let simple = ty.text.rsplit('.').next()?;
    let &(package, name, argc) = FUNCTIONAL.iter().find(|(_, name, _)| *name == simple)?;
    Some((Asked { ty, package, name }, argc))
}

/// The call `node` of a method called one of `names`, on a variable, a type, a
/// new object or nothing, or of the constructor of a class called one of them;
/// or the reference `node` to such a method, if [`asked`] knows its interface.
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
    let is_reference = node.kind() == "method_reference";
    let (name, receiver, on) = if node.kind() == "object_creation_expression" {
        let class = place.type_ref(created(node)?, true)?;
        (class.text, class, On::Constructor)
    } else {
        // A reference has no field names. `K::<T>m` has more parts, and the
        // name in `K::new` is no identifier.
        let (object, name) = if is_reference {
            let parts = children(node);
            let &[object, _, name] = parts.as_slice() else {
                return None;
            };
            (name.kind() == "identifier").then_some(())?;
            (Some(object), name)
        } else {
            let object = node.child_by_field_name("object");
            (object, node.child_by_field_name("name")?)
        };
        let name = text(name, src)?;
        if !names.contains(name) {
            return None;
        }
        // `k.super.m()` and the like have more parts.
        if children(node).iter().any(|c| c.kind() == "super") {
            return None;
        }
        let (receiver, on) = match object {
            None => {
                let own = TypeRef {
                    within: Some(t),
                    ..unknown(ty.name)
                };
                (own, On::Bare)
            }
            Some(object) => match object.kind() {
                // Unless a variable of the name is found.
                "identifier" | "type_identifier" => (unknown(text(object, src)?), On::Type),
                "field_access" if object.child_by_field_name("object")?.kind() == "this" => {
                    let parts = children(object);
                    (parts.len() == 3).then_some(())?;
                    let field = object.child_by_field_name("field")?;
                    (unknown(text(field, src)?), On::Variable)
                }
                "object_creation_expression" => (place.type_ref(created(object)?, true)?, On::New),
                _ => return None,
            },
        };
        (name, receiver, on)
    };
    if !names.contains(name) {
        return None;
    }
    let mut using = Use::Call;
    let mut interface = None;
    let argc = if is_reference {
        let (of, argc) = asked(node, parents, place)?;
        (using, interface) = (Use::Reference, Some(of));
        argc
    } else {
        children(node.child_by_field_name("arguments")?)
            .iter()
            .filter(|n| n.is_named())
            .count()
    };

    let mut handled = Vec::new();
    let mut unclear = false;
    let mut take = |types: Vec<Option<TypeRef<'a>>>, unclear: &mut bool| {
        *unclear |= types.iter().any(Option::is_none);
        handled.extend(types.into_iter().flatten());
    };
    let mut static_context = false;
    let mut callable = None;
    // The declaration and the name of the field whose initializer has it.
    let mut field = None;
    let mut below = node;
    // Only the innermost lambda decides, and nothing around it or a reference
    // handles what is thrown in there.
    let mut in_lambda = is_reference;
    for (i, &up) in parents.iter().enumerate().rev() {
        match up.kind() {
            "method_declaration" | "constructor_declaration" => {
                callable = Some(up);
                break;
            }
            "explicit_constructor_invocation" => static_context = true,
            "lambda_expression" if !in_lambda => {
                in_lambda = true;
                match parents.get(..i).and_then(|above| asked(up, above, place)) {
                    Some((of, _)) => (using, interface) = (Use::Lambda, Some(of)),
                    None => unclear = true,
                }
            }
            "try_statement" | "try_with_resources_statement" if in_lambda => {}
            "try_statement" | "try_with_resources_statement" => {
                let is = |field: &str| up.child_by_field_name(field) == Some(below);
                let guarded = is("body") || is("resources");
                for part in children(up) {
                    match part.kind() {
                        "catch_clause" if guarded => {
                            let types = caught(part).map(|c| place.types(c, false));
                            unclear |= types.is_none();
                            take(types.unwrap_or_default(), &mut unclear);
                        }
                        "finally_clause" if part != below => {
                            unclear |= *callables
                                .drops
                                .entry(part.id())
                                .or_insert_with(|| may_drop(part));
                        }
                        _ => {}
                    }
                }
            }
            "field_declaration" | "constant_declaration" => {
                // A lambda runs later.
                (!in_lambda).then_some(())?;
                // The `throws` of a constructor may allow what the initializer
                // of an instance field throws.
                let is_static = up.kind() == "constant_declaration" || has_modifier(up, "static");
                let has_constructor = || {
                    let body = parents.get(..i).and_then(<[Node]>::last);
                    body.map_or(true, |body| {
                        children(*body)
                            .iter()
                            .any(|c| c.kind() == "constructor_declaration")
                    })
                };
                if !is_static && (ty.generates_constructors || has_constructor()) {
                    return None;
                }
                static_context = is_static;
                field = Some((up, below.child_by_field_name("name")?));
                break;
            }
            // An initializer block, or a compact constructor.
            "compact_constructor_declaration" | "static_initializer" => return None,
            kind if is_type_body(kind) || kind == "enum_body" => return None,
            _ => {}
        }
        below = up;
    }
    let (callable, caller) = match field {
        Some((declaration, name)) => {
            // Only methods are followed there.
            (on != On::Constructor).then_some(())?;
            using = Use::Field;
            (declaration, name)
        }
        None => {
            let callable = callable?;
            static_context |= has_modifier(callable, "static");
            (callable, callable.child_by_field_name("name")?)
        }
    };
    for part in children(callable) {
        match part.kind() {
            "throws" if !in_lambda => take(place.types(part, false), &mut unclear),
            "modifiers" => unclear |= may_handle(part, src),
            _ => {}
        }
    }

    let (receiver, on) = if on == On::Type {
        let binders = callables
            .binders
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
    // The body of an interface has constants, which are not followed.
    (ty.kind != Kind::Body).then_some(())?;
    Some(Call {
        file: place.file,
        ty: t,
        caller: text(caller, src)?,
        name,
        argc,
        on,
        using,
        asked: interface,
        line: node.start_position().row + 1,
        static_context,
        receiver,
        handled,
        unclear,
        guard: None,
        is_value: field.is_some_and(|(declaration, _)| {
            children(declaration)
                .iter()
                .any(|d| d.child_by_field_name("value") == Some(node))
        }),
    })
}

/// Whether the `modifiers` of a caller have an annotation that is not one of
/// [`HARMLESS`].
fn may_handle(modifiers: Node, src: &str) -> bool {
    children(modifiers).iter().any(|a| {
        let name = || text(a.child_by_field_name("name")?, src);
        is_annotation(a.kind()) && !name().is_some_and(|n| HARMLESS.contains(&n))
    })
}

/// The `super(..)` that the constructor `ctor` of the type `ty` runs, written or
/// implicit, if the superclass is called one of `names`. Without `ctor`, that
/// of the constructor Java adds to a class that has none.
fn super_call<'a>(
    ctor: Option<Node>,
    names: &HashSet<&str>,
    place: &Place<'a>,
    (t, ty): (usize, &Type<'a>),
) -> Option<Call<'a>> {
    let receiver = ty.superclass.flatten()?;
    let read = ty.named && ty.kind == Kind::Class && names.contains(receiver.text);
    read.then_some(())?;
    let mut argc = 0;
    let mut handled = Vec::new();
    let mut unclear = ctor.is_none() && ty.generates_constructors;
    if let Some(ctor) = ctor {
        let written = children(ctor.child_by_field_name("body")?)
            .into_iter()
            .find(|c| c.kind() == "explicit_constructor_invocation");
        if let Some(call) = written {
            // Not `this(..)` or `outer.super(..)`.
            let plain = call.child_by_field_name("object").is_none()
                && call.child_by_field_name("constructor")?.kind() == "super";
            plain.then_some(())?;
            argc = children(call.child_by_field_name("arguments")?)
                .iter()
                .filter(|n| n.is_named())
                .count();
        }
        for part in children(ctor) {
            match part.kind() {
                "throws" => {
                    let types = place.types(part, false);
                    unclear |= types.iter().any(Option::is_none);
                    handled.extend(types.into_iter().flatten());
                }
                "modifiers" => unclear |= may_handle(part, place.src),
                _ => {}
            }
        }
    }
    Some(Call {
        file: place.file,
        ty: t,
        caller: ty.name,
        name: receiver.text,
        argc,
        on: On::Super,
        using: Use::Super,
        asked: None,
        // Only read with `asked`.
        line: 0,
        static_context: true,
        receiver,
        handled,
        unclear,
        guard: None,
        is_value: false,
    })
}

impl Try<'_> {
    /// Note a node of this kind in the body.
    fn add(&mut self, kind: &str) {
        match kind {
            "method_invocation" | "object_creation_expression" => self.parts += 1,
            "try_statement"
            | "try_with_resources_statement"
            | "throw_statement"
            | "lambda_expression"
            | "method_reference"
            | "template_expression"
            | "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "class_body" => self.unclear = true,
            _ => {}
        }
    }
}

/// The `try_statement` `node`, before its body is read.
fn guard<'a>(node: Node, place: &Place<'a>) -> Try<'a> {
    let mut caught_types = Vec::new();
    for clause in children(node) {
        if clause.kind() == "catch_clause" {
            match caught(clause) {
                Some(types) => caught_types.extend(place.types(types, false)),
                None => caught_types.push(None),
            }
        }
    }
    Try {
        caught: caught_types,
        parts: 0,
        unclear: false,
    }
}

/// The `catch_type` of a `catch_clause`.
fn caught(clause: Node) -> Option<Node> {
    let param = children(clause)
        .into_iter()
        .find(|c| c.kind() == "catch_formal_parameter")?;
    children(param)
        .into_iter()
        .find(|c| c.kind() == "catch_type")
}

/// Whether a `finally` may end in another way than at its end, which drops
/// the exception.
fn may_drop(finally: Node) -> bool {
    let mut todo = vec![finally];
    while let Some(node) = todo.pop() {
        if matches!(
            node.kind(),
            "return_statement"
                | "throw_statement"
                | "break_statement"
                | "continue_statement"
                | "yield_statement"
                | "while_statement"
                | "do_statement"
                | "for_statement"
                | "enhanced_for_statement"
        ) {
            return true;
        }
        todo.extend(children(node));
    }
    false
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

    const K: &str = "class K {\n    void run() {\n    }\n}\n";
    const THROWS: &str = "class K {\n    void run() throws java.io.IOException {\n    }\n}\n";
    const B: &str = "class B {\n    void b(K k) {\n        k.run();\n    }\n}\n";

    /// The candidates of a merge of `K.java`, `old` in base, on one side and
    /// a new `B.java` on the other.
    fn names(old: &str, k: &str, b: &str) -> Vec<String> {
        found(old, k, b, false)
    }

    /// The same for [`dropped`] with `drops`.
    fn found(old: &str, k: &str, b: &str, drops: bool) -> Vec<String> {
        let lang = crate::Language::from_path(Path::new("K.java")).unwrap();
        let found =
            [[k, old, "", b], [old, k, b, ""]].map(|[k_ours, k_theirs, b_ours, b_theirs]| {
                let files = [
                    analyze(lang, Some("K.java"), [old, k_ours, k_theirs, k]).unwrap(),
                    analyze(lang, Some("B.java"), ["", b_ours, b_theirs, b]).unwrap(),
                ];
                let files: Vec<&FileAnalysis> = files.iter().collect();
                let found = if drops {
                    dropped(&files)
                } else {
                    candidates(&files)
                };
                found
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
        assert_eq!(names(K, THROWS, B), ["K.run"]);
        let edited = K.replace("{\n    }", "{\n        go(\"throws X\");\n    }");
        let javadoc = K.replace("    void", "    /** @throws X never */\n    void");
        let comment = K.replace("() {", "() /* throws X */ {");
        let overload = THROWS.replace("    void", "    void run(int x) {\n    }\n\n    void");
        let [fixed, fixed_throws] = [K, THROWS].map(|k| k.replace("void", "static void"));
        let static_call = B.replace("k.run()", "K.run()");
        assert_eq!(names(&fixed, &fixed_throws, &static_call), ["K.run"]);
        let [made, made_throws] = [K, THROWS].map(|k| k.replace("void run", "K"));
        let new = "class B {\n    Object b() {\n        return new K();\n    }\n}\n";
        assert_eq!(names(&made, &made_throws, new), ["K.K"]);
        for (what, old, k, b) in [
            ("a constructor throws alone", &*made, &*made_throws, ""),
            ("a new alone", &made, &made, new),
            (
                "a constructor throws and a file without the name",
                &made,
                &made_throws,
                "class B {\n}\n",
            ),
            ("a static throws alone", &*fixed, &*fixed_throws, ""),
            ("a static call alone", &fixed, &fixed, &static_call),
            ("a body edit and a call", K, edited.as_str(), B),
            ("a Javadoc @throws and a call", K, &javadoc, B),
            ("a comment and a call", K, &comment, B),
            ("a throws alone", K, THROWS, ""),
            ("a call alone", K, K, B),
            ("a removed throws and a call", THROWS, K, B),
            ("an overload", K, &overload, B),
            (
                "a throws and a file without the name",
                K,
                THROWS,
                "class B {\n}\n",
            ),
        ] {
            assert!(names(old, k, b).is_empty(), "{what}");
        }
    }

    #[test]
    fn other_changes_drop_nothing() {
        let dropped = |old: &str, k: &str, b: &str| found(old, k, b, true);
        let catch = "class B {\n    void b(K k) {\n        try {\n            k.run();\n        } catch (java.io.IOException e) {\n        }\n    }\n}\n";
        let sub = "class B extends K {\n    @Override void run() throws java.io.IOException {\n    }\n}\n";
        assert_eq!(dropped(THROWS, K, catch), ["K.run"]);
        assert_eq!(dropped(THROWS, K, sub), ["K.run"]);
        let edited = THROWS.replace("{\n    }", "{\n        go(\"throws X\");\n    }");
        let javadoc = THROWS.replace("    void", "    /** @throws X never */\n    void");
        let comment = THROWS.replace("IOException", "IOException /* , X */");
        let wider = THROWS.replace("IOException", "IOException, X");
        for (what, old, k, b) in [
            ("a body edit", THROWS, &*edited, catch),
            ("a Javadoc change", THROWS, &javadoc, catch),
            ("a Javadoc removed", &javadoc, THROWS, catch),
            ("a comment removed", &comment, THROWS, catch),
            ("an added throws", K, THROWS, catch),
            ("another added throws", THROWS, &wider, catch),
            ("a drop alone", THROWS, K, ""),
            ("a catch alone", THROWS, THROWS, catch),
            ("a file with neither", THROWS, K, B),
            (
                "a file without the name",
                THROWS,
                K,
                "class B {\n    void b() throws X {\n    }\n}\n",
            ),
        ] {
            assert!(dropped(old, k, b).is_empty(), "{what}");
        }
    }

    #[test]
    fn throws_text_reads_only_the_header() {
        for (text, want) in [
            ("void f() {}", ""),
            ("void f() throws A , b . C{ throw x; }", "A,b.C"),
            (
                "/** throws X { */ @S(\"throws Y {\") void f()\n  throws /* no */ A;",
                "A",
            ),
            (
                "@S({\"a\\\"\", \"b\"}) void f() throws A // B\n , C {",
                "A,C",
            ),
            ("void throwsA() {}", ""),
            ("/* never closed", ""),
        ] {
            assert_eq!(throws_text(text), want, "{text}");
        }
    }

    /// Every parent in the table is in it, up to `Throwable`.
    #[test]
    fn the_jdk_table_is_complete() {
        for &(package, name, _) in JDK {
            let chain = jdk_parents((package, name));
            assert_eq!(chain.last().unwrap(), "java.lang.Throwable", "{name}");
            let same = JDK.iter().filter(|(_, n, _)| *n == name).count();
            assert_eq!(same, 1, "{name} is there twice");
        }
    }
}
