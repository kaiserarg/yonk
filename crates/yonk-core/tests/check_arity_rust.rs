//! A Rust function whose parameters one side changed, and a call to it that
//! the other side wrote for the old ones (beads yonk-laoie and, for calls into
//! other files and modules, yonk-k8rmt). A tuple struct and a tuple variant
//! are such functions too (bead yonk-4famp).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// One side replaces `old` (the `{P}` of `text`) by `new`; the other puts
/// `call` in the place of `{C}`, which is empty before.
#[derive(Clone, Copy)]
struct Case<'a> {
    name: &'a str,
    text: &'a str,
    old: &'a str,
    new: &'a str,
    call: &'a str,
}

/// The case of the bead.
const FREE: Case = Case {
    name: "",
    text: "fn k({P}) {}\n\nfn pad1() {\n    one();\n    two();\n}\n{C}",
    old: "a: u8",
    new: "a: u8, b: u8",
    call: "\nfn h() {\n    k(1);\n}\n",
};

/// An associated function.
const ASSOC: Case = Case {
    text: "struct T { z: u8 }\nimpl T {\n    fn k({P}) {}\n    fn new() -> Self { T { z: 1 } }\n    fn other() -> u8 { 1 }\n{C}}\n",
    call: "    fn h() { T::k(1); }\n",
    ..FREE
};

/// A method, called outside the `impl`.
const METHOD: Case = Case {
    text: "struct T { z: u8 }\nstruct U;\nimpl T {\n    fn k(&self, {P}) {}\n    fn new() -> Self { T { z: 1 } }\n    async fn later() -> Self { T { z: 1 } }\n    fn other() -> u8 { 1 }\n}\n{C}",
    call: "fn h(x: T) { x.k(1); }\n",
    ..FREE
};

/// A tuple struct.
const TUPLE: Case = Case {
    text: "struct k({P});\n{C}",
    old: "u8",
    new: "u8, u8",
    call: "fn h() { k(1); }\n",
    ..FREE
};

/// A tuple variant.
const VARIANT: Case = Case {
    text: "enum T { A, k({P}) }\n{C}",
    call: "fn h() { T::k(1); }\n",
    ..TUPLE
};

const PATH: &str = "x.rs";

fn assert_parses(name: &str, path: &str, src: &str) {
    let lang = Language::from_path(Path::new(path)).expect("a known language");
    let parsed = parse_entities(lang, src);
    assert!(parsed.is_ok(), "{name}: {path}: {parsed:?}\n{src}");
}

/// A file: its path, and its text in base, with the parameters changed, with
/// the call added, and with both.
type Versions<'a> = (&'a str, [String; 4]);

fn versions<'a>(case: &Case<'a>) -> Vec<Versions<'a>> {
    file_versions(&Files {
        name: case.name,
        files: &[(PATH, case.text)],
        old: case.old,
        new: case.new,
        call: case.call,
        at: &[],
    })
}

/// [`Case`] with several files, each a path and a text that may have `{P}`
/// and `{C}`, and the paths of the files that get a finding.
#[derive(Clone, Copy)]
struct Files<'f, 'a> {
    name: &'a str,
    files: &'f [(&'a str, &'a str)],
    old: &'a str,
    new: &'a str,
    call: &'a str,
    at: &'f [&'a str],
}

fn file_versions<'a>(case: &Files<'_, 'a>) -> Vec<Versions<'a>> {
    case.files
        .iter()
        .map(|&(path, text)| {
            let fill = |params: &str, call: &str| text.replace("{P}", params).replace("{C}", call);
            let texts = [
                fill(case.old, ""),
                fill(case.new, ""),
                fill(case.old, case.call),
                fill(case.new, case.call),
            ];
            (path, texts)
        })
        .collect()
}

/// The arity findings, as (path, symbol, side, message), when `side` changed
/// the parameters.
fn check(files: &[Versions], side: MergeSide) -> Vec<(String, String, MergeSide, String)> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, params, call, merged])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (params, call),
                MergeSide::Theirs => (call, params),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
        .into_iter()
        .filter(|f| f.kind == FindingKind::ArityMismatch)
        .map(|f| {
            let side = f.side.expect("the changing side");
            (f.path.expect("a path"), f.symbol, side, f.message)
        })
        .collect()
}

fn findings(case: &Case, side: MergeSide) -> Vec<(String, String, MergeSide)> {
    findings_in(case.name, &versions(case), side)
}

fn findings_in(
    name: &str,
    files: &[Versions],
    side: MergeSide,
) -> Vec<(String, String, MergeSide)> {
    for (path, texts) in files {
        for src in texts {
            assert_parses(name, path, src);
        }
    }
    check(files, side)
        .into_iter()
        .map(|(path, symbol, side, _)| (path, symbol, side))
        .collect()
}

fn one_finding(cases: &[Case]) {
    for case in cases {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(
                findings(case, side),
                [(PATH.to_string(), "k".to_string(), side)],
                "{} ({side:?} changed the parameters)",
                case.name
            );
        }
    }
}

/// No finding, and the call is really there.
fn no_finding(cases: &[Case]) {
    for case in cases {
        let files = versions(case);
        assert!(
            files.iter().any(|(_, t)| t[0] != t[2]) && files.iter().any(|(_, t)| t[0] != t[1]),
            "{}: a side changes nothing",
            case.name
        );
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(
                findings(case, side),
                [],
                "{} ({side:?} changed the parameters)",
                case.name
            );
        }
    }
}

#[rustfmt::skip]
#[test]
fn a_path_call_for_the_old_parameters_is_reported() {
    one_finding(&[
        Case { name: "parameter added", ..FREE },
        Case { name: "parameter removed", old: "a: u8, b: u8", new: "a: u8", call: "fn h() { k(1, 2); }\n", ..FREE },
        Case { name: "only parameter removed", new: "", ..FREE },
        Case { name: "comments are no arguments or parameters", old: "a: u8 /* one */", new: "a: u8, /* two */ b: u8", call: "fn h() { k(/* a */ 1 // x\n); }\n", ..FREE },
        Case { name: "type arguments", text: "fn k<V>({P}) {}\n{C}", call: "fn h() { k::<u8>(1); }\n", ..FREE },
        Case { name: "allowed attributes", text: "/// Doc.\n#[inline]\n// note\n#[cfg(unix)]\nfn k({P}) {}\n{C}", ..FREE },
        Case { name: "extern function", text: "extern \"C\" { fn k({P}); }\n{C}", call: "fn h() { unsafe { k(1) }; }\n", ..FREE },
        Case { name: "in a constant", call: "const H: () = k(1);\n", ..FREE },
        Case { name: "in its own body", text: "fn k({P}) { {C} }\n", call: "k(1);", ..FREE },
        Case { name: "the value of a let of its name", call: "fn h(o: Option<u8>) { let k = k(1); }\n", ..FREE },
        Case { name: "before a let of its name", call: "fn h(o: Option<u8>) { k(1); let k = 2; }\n", ..FREE },
        Case { name: "after the block of a let of its name", call: "fn h(o: Option<u8>) { { let k = 2; } k(1); }\n", ..FREE },
        Case { name: "beside a closure with a parameter of its name", call: "fn h(o: Option<u8>) { let f = |k: u8| k; k(1); }\n", ..FREE },
        Case { name: "in a match guard", call: "fn h(o: Option<u8>) { match o { _ if k(1) == () => {} _ => {} } }\n", ..FREE },
        Case { name: "in a module", text: "mod m {\n    fn k({P}) {}\n{C}}\n", ..FREE },
        Case { name: "use super::*", text: "fn k({P}) {}\nmod tests {\n    use super::*;\n{C}}\n", ..FREE },
        Case { name: "use super::k", text: "fn k({P}) {}\nmod tests {\n    use super::k;\n{C}}\n", ..FREE },
        Case { name: "use super::{..}", text: "fn k({P}) {}\nmod tests {\n    use super::{k, z};\n{C}}\n", ..FREE },
        Case { name: "two modules up", text: "fn k({P}) {}\nmod a {\n    use super::*;\n    mod b {\n        use super::*;\n{C}    }\n}\n", ..FREE },
        Case { name: "T::k", ..ASSOC },
        Case { name: "Self::k", call: "    fn h() { Self::k(1); }\n", ..ASSOC },
        Case { name: "parameter removed, T::k", old: "a: u8, b: u8", new: "a: u8", call: "    fn h() { T::k(1, 2); }\n", ..ASSOC },
        Case { name: "generic type", text: "struct T<V>(V);\nimpl<V> T<V> {\n    fn k({P}) {}\n}\n{C}", call: "fn h() { T::<u8>::k(1); }\n", ..ASSOC },
        Case { name: "enum", text: "enum T { A }\nimpl T {\n    fn k({P}) {}\n{C}}\n", ..ASSOC },
        Case { name: "trait method through Self::k", text: "trait Tr {\n    fn k({P});\n{C}}\n", call: "    fn h() { Self::k(1); }\n", ..ASSOC },
        Case { name: "trait method of an impl through Self::k", text: "struct T;\nimpl Tr for T {\n    fn k({P}) {}\n{C}}\n", call: "    fn h() { Self::k(1); }\n", ..ASSOC },
        Case { name: "from a child module", text: "struct T;\nimpl T {\n    fn k({P}) {}\n}\nmod tests {\n    use super::*;\n{C}}\n", call: "fn h() { T::k(1); }\n", ..ASSOC },
        Case { name: "T::k with the receiver", call: "fn h(x: T) { T::k(&x, 1); }\n", ..METHOD },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_method_call_for_the_old_parameters_is_reported() {
    one_finding(&[
        Case { name: "x: T", ..METHOD },
        Case { name: "parameter removed", old: "a: u8, b: u8", new: "a: u8", call: "fn h(x: T) { x.k(1, 2); }\n", ..METHOD },
        Case { name: "x: &T", call: "fn h(x: &T) { x.k(1); }\n", ..METHOD },
        Case { name: "x: &mut T", call: "fn h(x: &mut T) { x.k(1); }\n", ..METHOD },
        Case { name: "let x: T", call: "fn h() { let x: T = make(); x.k(1); }\n", ..METHOD },
        Case { name: "let x = T { .. }", call: "fn h() { let mut x = T { z: 1 }; x.k(1); }\n", ..METHOD },
        Case { name: "let x = T::new()", call: "fn h() { let x = T::new(); x.k(1); }\n", ..METHOD },
        Case { name: "closure parameter", call: "fn h() { each(|x: &T| x.k(1)); }\n", ..METHOD },
        Case { name: "type arguments", call: "fn h(x: T) { x.k::<u8>(1); }\n", ..METHOD },
        Case { name: "self.k", text: "struct T;\nimpl T {\n    fn k(&self, {P}) {}\n{C}}\n", call: "    fn h(&mut self) { self.k(1); }\n", ..ASSOC },
        Case { name: "a typed self", text: "struct T;\nimpl T {\n    fn k(self: &Self, {P}) {}\n{C}}\n", call: "    fn h(self: &Self, o: &Self) { o.k(1); }\n", ..ASSOC },
        Case { name: "self.k in a trait", text: "trait Tr {\n    fn k(&self, {P});\n{C}}\n", call: "    fn h(&self) { self.k(1); }\n", ..ASSOC },
        Case { name: "generic type", text: "struct T<V>(V);\nimpl<V> T<V> {\n    fn k(&self, {P}) {}\n}\n{C}", call: "fn h(x: &T<u8>) { x.k(1); }\n", ..ASSOC },
        Case { name: "self removed", text: "struct T;\nimpl T {\n    fn k({P}) {}\n}\n{C}", old: "&self, a: u8", new: "a: u8", call: "fn h(x: &T) { x.k(1); }\n" },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_constructor_call_for_the_old_fields_is_reported() {
    one_finding(&[
        Case { name: "field added", ..TUPLE },
        Case { name: "field removed", old: "u8, u8", new: "u8", call: "fn h() { k(1, 2); }\n", ..TUPLE },
        Case { name: "no field before", old: "", new: "u8", call: "fn h() { k(); }\n", ..TUPLE },
        Case { name: "visibility and comments are no fields", old: "pub u8 /* one */", new: "pub u8, // two\n pub(crate) u8,", ..TUPLE },
        Case { name: "generic struct", text: "struct k<V>({P}) where V: Tr;\n{C}", old: "V", new: "V, u8", call: "fn h() { k::<u8>(1); }\n" },
        Case { name: "allowed attributes", text: "#[derive(Clone)]\n#[repr(C)]\n#[non_exhaustive]\n#[serde(transparent)]\nstruct k({P});\n{C}", ..TUPLE },
        Case { name: "a field attribute", new: "u8, #[serde(skip)] u8", ..TUPLE },
        Case { name: "in a constant", call: "const H: k = k(1);\n", ..TUPLE },
        Case { name: "use super::*", text: "struct k({P});\nmod tests {\n    use super::*;\n{C}}\n", ..TUPLE },
        Case { name: "Self(..)", call: "impl k { fn h() -> Self { Self(1) } }\n", ..TUPLE },
        Case { name: "Self(..) in a trait impl", call: "impl Tr for k { fn h() -> Self { Self(1) } }\n", ..TUPLE },
        Case { name: "Self(..) in a generic impl", text: "struct k<V>({P});\n{C}", old: "V", new: "V, u8", call: "impl<V> k<V> { fn h(v: V) -> Self { Self(v) } }\n" },
        Case { name: "T::k", ..VARIANT },
        Case { name: "variant field removed", old: "u8, u8", new: "u8", call: "fn h() { T::k(1, 2); }\n", ..VARIANT },
        Case { name: "Self::k", call: "impl T { fn h() -> Self { Self::k(1) } }\n", ..VARIANT },
        Case { name: "generic enum", text: "enum T<V> { A(V), k({P}) }\n{C}", call: "fn h() { T::<u8>::k(1); }\n", ..VARIANT },
        Case { name: "an attribute of the variant", text: "#[derive(Error)]\nenum T {\n    A,\n    #[error(\"x\")]\n    k({P}),\n}\n{C}", new: "u8, #[from] E", ..VARIANT },
    ]);
}

#[rustfmt::skip]
#[test]
fn an_uncertain_constructor_is_not_reported() {
    no_finding(&[
        Case { name: "only a type changed", new: "u16", ..TUPLE },
        Case { name: "tuple to named fields", text: "struct k{P}\n{C}", old: "(u8);", new: "{ a: u8, b: u8 }", ..TUPLE },
        Case { name: "variant to named fields", text: "enum T { A, k{P} }\n{C}", old: "(u8)", new: "{ a: u8, b: u8 }", ..VARIANT },
        Case { name: "a field under a cfg", new: "u8, #[cfg(x)] u8", ..TUPLE },
        Case { name: "a field under a cfg_attr", new: "u8, #[cfg_attr(x, cfg(y))] u8", ..TUPLE },
        Case { name: "a variant field under a cfg", new: "u8, #[cfg(x)] u8", ..VARIANT },
        Case { name: "an unknown attribute of the struct", text: "#[rewrite]\nstruct k({P});\n{C}", ..TUPLE },
        Case { name: "a cfg_attr of the struct", text: "#[cfg_attr(x, rewrite)]\nstruct k({P});\n{C}", ..TUPLE },
        Case { name: "an unknown attribute of the enum", text: "#[rewrite]\nenum T { A, k({P}) }\n{C}", ..VARIANT },
        Case { name: "two cfg structs", text: "#[cfg(unix)]\nstruct k({P});\n#[cfg(windows)]\nstruct k(u8);\n{C}", ..TUPLE },
        Case { name: "Self(..) of two cfg structs", text: "#[cfg(unix)]\nstruct k({P});\n#[cfg(windows)]\nstruct k(u8);\n{C}", call: "impl k { fn h() -> Self { Self(1) } }\n", ..TUPLE },
        Case { name: "two cfg variants", text: "enum T {\n    #[cfg(unix)]\n    k({P}),\n    #[cfg(windows)]\n    k(u8),\n}\n{C}", ..VARIANT },
        Case { name: "a variant and a function", text: "enum T { A, k({P}) }\nimpl T { fn k(a: u8) {} }\n{C}", ..VARIANT },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_that_is_not_of_the_constructor_is_not_reported() {
    no_finding(&[
        Case { name: "fits the new fields", call: "fn h() { k(1, 2); }\n", ..TUPLE },
        Case { name: "Self(..) fits the new fields", call: "impl k { fn h() -> Self { Self(1, 2) } }\n", ..TUPLE },
        Case { name: "variant fits the new fields", call: "fn h() { T::k(1, 2); }\n", ..VARIANT },
        Case { name: "in a macro", call: "fn h() { foo!(k(1)); }\n", ..TUPLE },
        Case { name: "a local k", call: "fn h() { let k = make(); k(1); }\n", ..TUPLE },
        Case { name: "a local struct k", call: "fn h() { struct k(u8); k(1); }\n", ..TUPLE },
        Case { name: "Self(..) of a local struct k", call: "fn h() { struct k(u8); impl k { fn z() -> Self { Self(1) } } }\n", ..TUPLE },
        Case { name: "imported from elsewhere", text: "struct k({P});\nmod m {\n    use super::*;\n    use other::k;\n{C}}\n", ..TUPLE },
        Case { name: "a module path", call: "fn h() { m::k(1); }\n", ..TUPLE },
        Case { name: "Self(..) of another struct", text: "struct k({P});\nstruct U(u8);\n{C}", call: "impl U { fn h() -> Self { Self(1) } }\n", ..TUPLE },
        Case { name: "Self(..) outside an impl", call: "fn h() { Self(1); }\n", ..TUPLE },
        Case { name: "a pattern", call: "fn h(x: k) { let k(a) = x; }\n", ..TUPLE },
        Case { name: "a variant by an imported name", call: "use T::*;\nfn h() { k(1); }\n", ..VARIANT },
        Case { name: "a variant of another enum", text: "enum T { A, k({P}) }\nenum U { k(u8) }\n{C}", call: "fn h() { U::k(1); }\n", ..VARIANT },
        Case { name: "a variant of a local enum T", call: "fn h() { enum T { k(u8) } T::k(1); }\n", ..VARIANT },
        Case { name: "a type parameter T", call: "fn h<T: Tr>() { T::k(1); }\n", ..VARIANT },
        Case { name: "Self::k of another enum", text: "enum T { A, k({P}) }\nenum U { k(u8) }\n{C}", call: "impl U { fn h() -> Self { Self::k(1) } }\n", ..VARIANT },
        Case { name: "a variant pattern", call: "fn h(x: T) { match x { T::k(a) => {} _ => {} } }\n", ..VARIANT },
    ]);
}

#[rustfmt::skip]
#[test]
fn an_unrelated_name_is_not_reported() {
    no_finding(&[
        Case { name: "k of another module", text: "mod m {\n    fn k({P}) {}\n}\n{C}", ..FREE },
        Case { name: "k of the parent, not imported", text: "fn k({P}) {}\nmod m {\n{C}}\n", ..FREE },
        Case { name: "its own k in a child module", text: "fn k({P}) {}\nmod m {\n    use super::*;\n    fn k(a: u8) {}\n{C}}\n", ..FREE },
        Case { name: "imported from elsewhere", text: "fn k({P}) {}\nmod m {\n    use super::*;\n    use other::k;\n{C}}\n", ..FREE },
        Case { name: "imported under its name", text: "fn k({P}) {}\nmod m {\n    use super::*;\n    use other::z as k;\n{C}}\n", ..FREE },
        Case { name: "a module path", call: "fn h(o: Option<u8>) { m::k(1); }\n", ..FREE },
        Case { name: "a method of its name", call: "fn h(o: Option<u8>) { o.k(1); }\n", ..FREE },
        Case { name: "a tuple struct hides the parent's k", text: "fn k({P}) {}\nmod m {\n    use super::*;\n    struct k(u8);\n{C}}\n", ..FREE },
        Case { name: "another type's k", text: "struct T;\nstruct U;\nimpl U { fn k(a: u8) {} }\nimpl T { fn k({P}) {} }\n{C}", call: "fn h() { U::k(1); }\n", ..ASSOC },
        Case { name: "free k beside T::k", call: "    fn h() { k(1); }\n", ..ASSOC },
        Case { name: "a type parameter T", call: "    fn h<T: Tr>() { T::k(1); }\n", ..ASSOC },
        Case { name: "a type parameter T of the impl", text: "struct T;\nimpl T { fn k({P}) {} }\nstruct U<V>(V);\nimpl<T: Tr> U<T> {\n{C}}\n", ..ASSOC },
        Case { name: "an impl for a type parameter T", text: "struct T;\nimpl<T: Z> Tr for T {\n    fn k({P}) {}\n}\n{C}", call: "fn h() { T::k(1); }\n", ..ASSOC },
        Case { name: "a local type T", call: "    fn h() { struct T; T::k(1); }\n", ..ASSOC },
        Case { name: "a local import of T", call: "    fn h() { use other::T; T::k(1); }\n", ..ASSOC },
        Case { name: "T of another file", text: "use other::T;\nimpl T {\n    fn k({P}) {}\n{C}}\n", ..ASSOC },
        Case { name: "an alias T", text: "struct T;\nimpl T { fn k({P}) {} }\nmod m {\n    use super::*;\n    type T = u8;\n{C}}\n", call: "fn h() { T::k(1); }\n", ..ASSOC },
        Case { name: "a variant T::k", text: "enum T { k(u8) }\nimpl T {\n    fn k({P}) {}\n{C}}\n", ..ASSOC },
        Case { name: "a receiver of another type", call: "fn h(x: U) { x.k(1); }\n", ..METHOD },
        Case { name: "a receiver of a foreign type", call: "fn h(x: Vec<T>) { x.k(1); }\n", ..METHOD },
        Case { name: "a receiver of no known type", call: "fn h() { let x = make(); x.k(1); }\n", ..METHOD },
        Case { name: "a receiver of a function that returns another type", call: "fn h() { let x = T::other(); x.k(1); }\n", ..METHOD },
        Case { name: "a receiver that is a future", call: "fn h() { let x = T::later(); x.k(1); }\n", ..METHOD },
        Case { name: "a receiver bound twice", call: "fn h(x: T) { let x = make(); x.k(1); }\n", ..METHOD },
        Case { name: "a receiver bound by a pattern", call: "fn h(x: T, (y, _): (U, T)) { y.k(1); }\n", ..METHOD },
        Case { name: "a receiver out of the block of its let", call: "fn h() { { let x = T::new(); } x.k(1); }\n", ..METHOD },
        Case { name: "a field", call: "fn h(x: T) { x.z.k(1); }\n", ..METHOD },
        Case { name: "a trait with the same method", text: "struct T;\nimpl T { fn k(&self, {P}) {} }\ntrait Tr { fn k(self, a: u8); }\n{C}", ..METHOD },
        Case { name: "a boxed self", text: "struct T;\nimpl T {\n    fn k(&self, {P}) {}\n{C}}\n", call: "    fn h(self: Box<Self>) { self.k(1); }\n", ..ASSOC },
    ]);
}

#[rustfmt::skip]
#[test]
fn an_uncountable_call_or_function_is_not_reported() {
    no_finding(&[
        Case { name: "in the arguments of a macro", call: "fn h(o: Option<u8>) { foo!(k(1)); }\n", ..FREE },
        Case { name: "an argument with an attribute", call: "fn h(o: Option<u8>) { k(#[cfg(x)] 1); }\n", ..FREE },
        Case { name: "two cfgs, one changed", text: "#[cfg(unix)]\nfn k({P}) {}\n#[cfg(windows)]\nfn k(a: u8) {}\n{C}", ..FREE },
        Case { name: "two cfgs, both changed", text: "#[cfg(unix)]\n{P}\n#[cfg(windows)]\nfn z() {}\n{C}", old: "fn k(a: u8) {}\n#[cfg(z)]\nfn k(a: u8) {}", new: "fn k(a: u8, b: u8) {}\n#[cfg(z)]\nfn k(a: u8, b: u8) {}", ..FREE },
        Case { name: "two modules under cfgs", text: "#[cfg(unix)]\nmod m {\n    fn k({P}) {}\n{C}}\n#[cfg(windows)]\nmod m {\n    fn k(a: u8) {}\n}\n", ..FREE },
        Case { name: "an unknown attribute", text: "#[rewrite]\nfn k({P}) {}\n{C}", ..FREE },
        Case { name: "an attribute by path", text: "#[a::test]\n#[inline]\nfn k({P}) {}\n{C}", ..FREE },
        Case { name: "an unknown attribute of the module", text: "#[bridge]\nmod m {\n    fn k({P}) {}\n{C}}\n", ..FREE },
        Case { name: "a parameter with an attribute", new: "a: u8, #[cfg(x)] b: u8", ..FREE },
        Case { name: "variadic", text: "extern \"C\" { fn k({P}); }\n{C}", new: "a: u8, b: u8, ...", ..FREE },
        Case { name: "an unknown attribute of the impl", text: "struct T;\n#[rewrite]\nimpl T {\n    fn k({P}) {}\n{C}}\n", ..ASSOC },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_hidden_name_is_not_reported() {
    no_finding(&[
        Case { name: "parameter", call: "fn h(k: fn(u8)) { k(1); }\n", ..FREE },
        Case { name: "closure parameter", call: "fn h(o: Option<u8>) { let f = |k: fn(u8)| k(1); }\n", ..FREE },
        Case { name: "untyped closure parameter", call: "fn h(o: Option<u8>) { let f = |k| k(1); }\n", ..FREE },
        Case { name: "earlier let", call: "fn h(o: Option<u8>) { let k = make(); k(1); }\n", ..FREE },
        Case { name: "earlier let, in a tuple", call: "fn h(o: Option<u8>) { let (k, _) = make(); { k(1); } }\n", ..FREE },
        Case { name: "match arm", call: "fn h(o: Option<u8>) { match o { Some(k) => k(1), None => {} } }\n", ..FREE },
        Case { name: "struct pattern", call: "fn h(o: Option<u8>) { match o { S { k } => k(1), _ => {} } }\n", ..FREE },
        Case { name: "if let", call: "fn h(o: Option<u8>) { if let Some(k) = o { k(1); } }\n", ..FREE },
        Case { name: "for", call: "fn h(o: Option<u8>) { for k in o { k(1); } }\n", ..FREE },
        Case { name: "nested function", call: "fn h(o: Option<u8>) { fn k(a: u8) {} k(1); }\n", ..FREE },
        Case { name: "nested constant", call: "fn h(o: Option<u8>) { const k: fn(u8) = z; k(1); }\n", ..FREE },
        Case { name: "glob import in the body", call: "fn h(o: Option<u8>) { use other::*; k(1); }\n", ..FREE },
        Case { name: "import in the body", call: "fn h(o: Option<u8>) { use other::{a, k}; k(1); }\n", ..FREE },
        Case { name: "a module in the body", call: "fn h(o: Option<u8>) { mod m { fn h() { k(1); } } }\n", ..FREE },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_that_fits_or_may_fit_is_not_reported() {
    no_finding(&[
        Case { name: "only a type changed", new: "a: u16", ..FREE },
        Case { name: "a base call that never fit", text: "fn k({P}) {}\nfn odd() { k(1, 2, 3); }\n{C}", ..FREE },
        Case { name: "a call for the new parameters", call: "fn h(o: Option<u8>) { k(1, 2); }\n", ..FREE },
        Case { name: "a path call after self became a parameter", text: "struct T;\nimpl T { fn k({P}) {} }\n{C}", old: "&self", new: "a: &T", call: "fn h(x: T) { T::k(&x); }\n" },
    ]);
}

#[test]
fn a_syntax_error_is_not_reported() {
    let case = Case {
        call: "fn h() { k(1; }\n",
        ..FREE
    };
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(check(&versions(&case), side), [], "{side:?}");
    }
}

#[test]
fn both_sides_or_no_side_changing_it_is_not_reported() {
    let [base, params, call, merged] = versions(&FREE).remove(0).1;
    let changed_too = call.replace("k(a: u8)", "k(a: u8, b: u8, c: u8)");
    assert_ne!(changed_too, call);
    let both = [&base, &params, &changed_too, &merged].map(Clone::clone);
    let kept_old = [&base, &params, &call, &call].map(Clone::clone);
    let control = [&base, &params, &call, &merged].map(Clone::clone);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let count = |texts: &[String; 4]| check(&[(PATH, texts.clone())], side).len();
        assert_eq!(count(&both), 0, "both, {side:?}");
        assert_eq!(count(&kept_old), 0, "kept, {side:?}");
        assert_eq!(count(&control), 1, "control, {side:?}");
    }
}

#[test]
fn the_message_tells_the_counts() {
    let message = |case: Case| {
        let found = check(&versions(&case), MergeSide::Ours);
        assert_eq!(found.len(), 1, "{found:?}");
        found[0].3.clone()
    };
    let two = "ours changed `k` to take 2 arguments, but theirs added 1 call with 1 argument that \
               the merge kept";
    assert_eq!(message(FREE), two);
    assert_eq!(message(TUPLE), two);
    assert_eq!(message(VARIANT), two);
    // `self` is not counted.
    assert_eq!(message(METHOD), two);
    // Unless one side added or removed it.
    let case = Case {
        text: "struct T;\nimpl T {\n    fn k({P}) {}\n}\n{C}",
        old: "&self",
        new: "a: u8",
        call: "fn h(x: &T) { x.k(); }\n",
        ..FREE
    };
    assert_eq!(
        message(case),
        "ours changed `k` to take 1 argument, but theirs added 1 call with 1 argument \
         (`self` included) that the merge kept"
    );
}

/// The check is iterative: deep code must not overflow the stack.
#[test]
fn deep_nesting_is_read() {
    let deep = format!("fn h() {{ {}1{}; }}\n", "k(".repeat(2000), ")".repeat(2000));
    let case = Case {
        call: &deep,
        ..FREE
    };
    assert_eq!(check(&versions(&case), MergeSide::Ours).len(), 1);
}

/// One finding in each file of `at`, whichever side changed the parameters.
fn check_files(cases: &[Files]) {
    for case in cases {
        let files = file_versions(case);
        assert!(
            files.iter().any(|(_, t)| t[0] != t[2]) && files.iter().any(|(_, t)| t[0] != t[1]),
            "{}: a side changes nothing",
            case.name
        );
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let expected: Vec<_> = case
                .at
                .iter()
                .map(|at| (at.to_string(), "k".to_string(), side))
                .collect();
            assert_eq!(
                findings_in(case.name, &files, side),
                expected,
                "{} ({side:?} changed the parameters)",
                case.name
            );
        }
    }
}

const K: &str = "pub fn k({P}) {}\n";
const M: (&str, &str) = ("src/m.rs", K);
const A: (&str, &str) = ("src/a.rs", "{C}");
const LIB: (&str, &str) = ("src/lib.rs", "mod a;\nmod m;\n");

/// A call in `src/a.rs` of the `k` in `src/m.rs`.
const ACROSS: Files = Files {
    name: "",
    files: &[M, A],
    old: "a: u8",
    new: "a: u8, b: u8",
    call: "fn h() { crate::m::k(1); }\n",
    at: &["src/a.rs"],
};

/// The same through an import in `src/a.rs`.
const IMPORTED: Files = Files {
    call: "fn h() { k(1); }\n",
    ..ACROSS
};

const T: (&str, &str) = (
    "src/m.rs",
    "pub struct T;\nimpl T {\n    pub fn k({P}) {}\n}\n",
);
const DOT: (&str, &str) = (
    "src/m.rs",
    "pub struct T;\nimpl T {\n    pub fn k(&self, {P}) {}\n}\n",
);

#[rustfmt::skip]
#[test]
fn a_call_by_a_module_path_is_reported() {
    check_files(&[
        Files { name: "without lib.rs", ..ACROSS },
        Files { name: "with lib.rs", files: &[LIB, M, A], ..ACROSS },
        Files { name: "with main.rs", files: &[("src/main.rs", LIB.1), M, A], ..ACROSS },
        Files { name: "only main.rs declares them", files: &[("src/lib.rs", "fn z() {}\n"), ("src/main.rs", LIB.1), M, A], ..ACROSS },
        Files { name: "in a crate of a workspace", files: &[("crates/x/src/m.rs", K), ("crates/x/src/a.rs", "{C}")], at: &["crates/x/src/a.rs"], ..ACROSS },
        Files { name: "m/mod.rs", files: &[LIB, ("src/m/mod.rs", K), A], ..ACROSS },
        Files { name: "a nested module", files: &[LIB, ("src/m.rs", "pub mod n;\n"), ("src/m/n.rs", K), A], call: "fn h() { crate::m::n::k(1); }\n", ..ACROSS },
        Files { name: "a nested module, its parent not in the merge", files: &[LIB, ("src/m/n.rs", K), A], call: "fn h() { crate::m::n::k(1); }\n", ..ACROSS },
        Files { name: "a file below an inline module", files: &[("src/lib.rs", "mod a;\nmod m { pub mod n; }\n"), ("src/m/n.rs", K), A], call: "fn h() { crate::m::n::k(1); }\n", ..ACROSS },
        Files { name: "an inline module of another file", files: &[LIB, ("src/m.rs", "pub mod n { pub fn k({P}) {} }\n"), A], call: "fn h() { crate::m::n::k(1); }\n", ..ACROSS },
        Files { name: "m::k with mod m;", files: &[("src/lib.rs", "mod m;\n{C}"), M], call: "fn h() { m::k(1); }\n", at: &["src/lib.rs"], ..ACROSS },
        Files { name: "m::k with mod m {}", files: &[(PATH, "mod m { pub fn k({P}) {} }\n{C}")], call: "fn h() { m::k(1); }\n", at: &[PATH], ..ACROSS },
        Files { name: "m::k with type arguments", files: &[("src/lib.rs", "mod m;\n{C}"), ("src/m.rs", "pub fn k<V>({P}) {}\n")], call: "fn h() { m::k::<u8>(1); }\n", at: &["src/lib.rs"], ..ACROSS },
        Files { name: "a local variable m", files: &[("src/lib.rs", "mod m;\n{C}"), M], call: "fn h(m: u8) { m::k(m); }\n", at: &["src/lib.rs"], ..ACROSS },
        Files { name: "crate::k", files: &[("src/lib.rs", "mod a;\npub fn k({P}) {}\n"), A], call: "fn h() { crate::k(1); }\n", ..ACROSS },
        Files { name: "crate::k in a file of tests/", files: &[("tests/x.rs", "fn k({P}) {}\nmod m {\n{C}}\n")], call: "fn h() { crate::k(1); }\n", at: &["tests/x.rs"], ..ACROSS },
        Files { name: "super::k", files: &[("src/lib.rs", "mod a;\npub fn k({P}) {}\n"), A], call: "fn h() { super::k(1); }\n", ..ACROSS },
        Files { name: "super::m::k", files: &[LIB, M, A], call: "fn h() { super::m::k(1); }\n", ..ACROSS },
        Files { name: "self::m::k", files: &[("src/lib.rs", "mod m;\n{C}"), M], call: "fn h() { self::m::k(1); }\n", at: &["src/lib.rs"], ..ACROSS },
        Files { name: "a parameter removed", old: "a: u8, b: u8", new: "a: u8", call: "fn h() { crate::m::k(1, 2); }\n", ..ACROSS },
        Files { name: "callers in files that lib.rs does not declare are left out", files: &[LIB, M, A, ("src/m/b.rs", "{C}"), ("src/c.rs", "{C}")], at: &["src/a.rs"], ..ACROSS },
        Files { name: "two callers in two files", files: &[M, A, ("src/b.rs", "{C}")], at: &["src/a.rs", "src/b.rs"], ..ACROSS },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_through_an_import_is_reported() {
    check_files(&[
        Files { name: "use crate::m::k", files: &[M, ("src/a.rs", "use crate::m::k;\n{C}")], ..IMPORTED },
        Files { name: "the same import twice", files: &[M, ("src/a.rs", "#[cfg(unix)]\nuse crate::m::k;\n#[cfg(windows)]\nuse crate::m::k;\n{C}")], ..IMPORTED },
        Files { name: "use crate::m::{k, z}", files: &[M, ("src/a.rs", "use crate::m::{k, z};\n{C}")], ..IMPORTED },
        Files { name: "use crate::{m::{k}}", files: &[M, ("src/a.rs", "use crate::{m::{k}, z};\n{C}")], ..IMPORTED },
        Files { name: "use super::m::k", files: &[M, ("src/a.rs", "use super::m::k;\n{C}")], ..IMPORTED },
        Files { name: "use crate::m", files: &[M, ("src/a.rs", "use crate::m;\n{C}")], call: "fn h() { m::k(1); }\n", ..ACROSS },
        Files { name: "use crate::m::{self}", files: &[M, ("src/a.rs", "use crate::m::{self};\n{C}")], call: "fn h() { m::k(1); }\n", ..ACROSS },
        Files { name: "a re-export", files: &[("src/lib.rs", "mod a;\nmod m;\npub use m::k;\n"), M, A], call: "fn h() { crate::k(1); }\n", ..ACROSS },
        Files { name: "an import of a re-export", files: &[("src/lib.rs", "mod a;\nmod m;\npub use self::m::k;\n"), M, ("src/a.rs", "use crate::k;\n{C}")], ..IMPORTED },
        Files { name: "use super::* in a file", files: &[("src/m.rs", "pub fn k({P}) {}\n#[cfg(test)]\nmod tests;\n"), ("src/m/tests.rs", "use super::*;\n{C}")], at: &["src/m/tests.rs"], ..IMPORTED },
        Files { name: "a module through use super::*", files: &[("src/lib.rs", "mod m;\nmod t {\n    use super::*;\n{C}}\n"), M], call: "fn h() { m::k(1); }\n", at: &["src/lib.rs"], ..ACROSS },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_on_a_type_of_another_file_is_reported() {
    check_files(&[
        Files { name: "crate::m::T::k", files: &[T, A], call: "fn h() { crate::m::T::k(1); }\n", ..ACROSS },
        Files { name: "crate::m::T::<u8>::k", files: &[("src/m.rs", "pub struct T<V>(V);\nimpl<V> T<V> {\n    pub fn k({P}) {}\n}\n"), A], call: "fn h() { crate::m::T::<u8>::k(1); }\n", ..ACROSS },
        Files { name: "use crate::m::T", files: &[T, ("src/a.rs", "use crate::m::T;\n{C}")], call: "fn h() { T::k(1); }\n", ..ACROSS },
        Files { name: "x: &T", files: &[DOT, ("src/a.rs", "use crate::m::T;\n{C}")], call: "fn h(x: &T) { x.k(1); }\n", ..ACROSS },
        Files { name: "an impl in another file than T", files: &[("src/t.rs", "pub struct T;\n"), ("src/m.rs", "use crate::t::T;\nimpl T {\n    pub fn k({P}) {}\n}\n"), ("src/a.rs", "use crate::t::T;\n{C}")], call: "fn h() { T::k(1); }\n", ..ACROSS },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_constructor_call_in_another_file_is_reported() {
    let tuple = ("src/m.rs", "pub struct k({P});\n");
    let variant = ("src/m.rs", "pub enum T { A, k({P}) }\n");
    let fields = Files { old: "u8", new: "u8, u8", ..ACROSS };
    let quiet = Files { at: &[], call: "fn h() { k(1); }\n", ..fields };
    check_files(&[
        Files { name: "crate::m::k", files: &[tuple, A], ..fields },
        Files { name: "use crate::m::k", files: &[tuple, ("src/a.rs", "use crate::m::k;\n{C}")], call: "fn h() { k(1); }\n", ..fields },
        Files { name: "Self(..) of an imported k", files: &[tuple, ("src/a.rs", "use crate::m::k;\n{C}")], call: "impl k { fn h() -> Self { Self(1) } }\n", ..fields },
        Files { name: "crate::m::T::k", files: &[variant, A], call: "fn h() { crate::m::T::k(1); }\n", ..fields },
        Files { name: "use crate::m::T", files: &[variant, ("src/a.rs", "use crate::m::T;\n{C}")], call: "fn h() { T::k(1); }\n", ..fields },
        // Not certain, or not followed.
        Files { name: "use other::k", files: &[tuple, ("src/a.rs", "use other::k;\n{C}")], ..quiet },
        Files { name: "Self(..) of another crate's k", files: &[tuple, ("src/a.rs", "use other::k;\n{C}")], call: "impl Tr for k { fn h() -> Self { Self(1) } }\n", ..quiet },
        Files { name: "use crate::m::T::k", files: &[variant, ("src/a.rs", "use crate::m::T::k;\n{C}")], ..quiet },
        Files { name: "use crate::m::T::*", files: &[variant, ("src/a.rs", "use crate::m::T::*;\n{C}")], ..quiet },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_that_may_reach_another_module_is_not_reported() {
    let quiet = Files { at: &[], ..ACROSS };
    let in_lib = Files { call: "fn h() { m::k(1); }\n", ..quiet };
    check_files(&[
        Files { name: "k of another module", files: &[M, ("src/n.rs", "pub fn k(a: u8) {}\n"), A], call: "fn h() { crate::n::k(1); }\n", ..quiet },
        Files { name: "m of another crate", files: &[("x/src/m.rs", K), ("y/src/m.rs", "pub fn k(a: u8) {}\n"), ("y/src/a.rs", "{C}")], ..quiet },
        Files { name: "m of another crate, not in the merge here", files: &[("x/src/m.rs", K), ("y/src/a.rs", "{C}")], ..quiet },
        Files { name: "#[path]", files: &[("src/lib.rs", "#[path = \"z.rs\"]\nmod m;\n{C}"), M], ..in_lib },
        Files { name: "#[path], from another file", files: &[("src/lib.rs", "mod a;\n#[path = \"z.rs\"]\nmod m;\n"), M, A], ..quiet },
        Files { name: "mod m under two cfgs", files: &[("src/lib.rs", "#[cfg(unix)]\nmod m;\n#[cfg(windows)]\nmod m { pub fn k(a: u8) {} }\n{C}"), M], ..in_lib },
        Files { name: "lib.rs does not declare m", files: &[("src/lib.rs", "mod a;\n"), M, A], ..quiet },
        Files { name: "a parent does not declare n", files: &[LIB, ("src/m.rs", "fn z() {}\n"), ("src/m/n.rs", K), A], call: "fn h() { crate::m::n::k(1); }\n", ..quiet },
        Files { name: "m.rs and m/mod.rs", files: &[LIB, M, ("src/m/mod.rs", "pub fn k(a: u8) {}\n"), A], ..quiet },
        Files { name: "lib.rs and main.rs declare m", files: &[LIB, ("src/main.rs", LIB.1), M, A], ..quiet },
        Files { name: "a file of src/bin", files: &[M, ("src/bin/x.rs", "{C}")], ..quiet },
        Files { name: "a module of src/bin/x", files: &[M, ("src/bin/x/a.rs", "{C}")], ..quiet },
        Files { name: "use other::m", files: &[M, ("src/a.rs", "use other::m;\n{C}")], ..in_lib },
        Files { name: "use other::k", files: &[M, ("src/a.rs", "use other::k;\n{C}")], call: "fn h() { k(1); }\n", ..quiet },
        Files { name: "two imports under cfgs", files: &[M, ("src/a.rs", "#[cfg(unix)]\nuse crate::m::k;\n#[cfg(windows)]\nuse crate::n::k;\n{C}")], call: "fn h() { k(1); }\n", ..quiet },
        Files { name: "an alias of m", files: &[M, ("src/a.rs", "use crate::m as n;\n{C}")], call: "fn h() { n::k(1); }\n", ..quiet },
        Files { name: "an alias named m", files: &[M, ("src/a.rs", "use crate::n as m;\n{C}")], ..in_lib },
        Files { name: "use crate::m::*", files: &[M, ("src/a.rs", "use crate::m::*;\n{C}")], call: "fn h() { k(1); }\n", ..quiet },
        Files { name: "m::k where m is not in scope", files: &[LIB, M, A], ..in_lib },
        Files { name: "::m::k", files: &[("src/lib.rs", "mod m;\n{C}"), M], call: "fn h() { ::m::k(1); }\n", ..quiet },
        Files { name: "use ::m::k", files: &[("src/lib.rs", "mod m;\nuse ::m::k;\n{C}"), M], call: "fn h() { k(1); }\n", ..quiet },
        Files { name: "use ::{m::k}", files: &[("src/lib.rs", "mod m;\nuse ::{m::k};\n{C}"), M], call: "fn h() { k(1); }\n", ..quiet },
        Files { name: "a use in the body", files: &[("src/lib.rs", "mod m;\n{C}"), M], call: "fn h() { use other::m; m::k(1); }\n", ..quiet },
        Files { name: "a module in the body", files: &[("src/lib.rs", "mod m;\n{C}"), M], call: "fn h() { mod m { pub fn k(a: u8) {} } m::k(1); }\n", ..quiet },
        Files { name: "a type parameter m", files: &[("src/lib.rs", "mod m;\n{C}"), M], call: "fn h<m: Tr>() { m::k(1); }\n", ..quiet },
        Files { name: "crate::k in a shared module of tests/", files: &[("tests/common/mod.rs", "pub fn k({P}) {}\n{C}")], call: "fn h() { crate::k(1); }\n", ..quiet },
        Files { name: "an associated type", files: &[(PATH, "struct T;\nimpl Tr for T {\n    type U = u8;\n    fn k({P}) {}\n{C}}\n")], call: "fn h() { Self::U::k(1); }\n", ..quiet },
        Files { name: "a base call in a third file that never fit", files: &[M, A, ("src/c.rs", "fn odd() { crate::m::k(1, 2, 3); }\n")], ..quiet },
        Files { name: "a trait of another file with the same method", files: &[DOT, ("src/a.rs", "use crate::m::T;\n{C}"), ("src/c.rs", "pub trait Tr { fn k(self, a: u8); }\n")], call: "fn h(x: T) { x.k(1); }\n", ..quiet },
        // They end: every lookup has a limit.
        Files { name: "an import cycle", files: &[M, ("src/a.rs", "use super::b::k;\n{C}"), ("src/b.rs", "pub use super::a::k;\n")], call: "fn h() { k(1); }\n", ..quiet },
        Files { name: "a module cycle", files: &[M, ("src/a.rs", "use b::a;\nuse a::b;\n{C}")], call: "fn h() { a::k(1); b::k(1); }\n", ..quiet },
        Files { name: "a module imported from itself", files: &[M, ("src/a.rs", "use m::m;\n{C}")], ..in_lib },
    ]);
}

#[test]
fn a_syntax_error_leaves_out_only_its_file() {
    let case = Files {
        files: &[M, A, ("src/b.rs", "{C}fn broken( {}\n")],
        ..ACROSS
    };
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = check(&file_versions(&case), side);
        let paths: Vec<&str> = found.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(paths, ["src/a.rs"], "{side:?}");
    }
}

/// A file that one version lacks has no text there.
#[test]
fn a_call_in_a_new_file_is_reported() {
    let mut files = file_versions(&Files {
        files: &[M, ("src/a.rs", "use crate::m;\n{C}")],
        call: "fn h() { m::k(1); }\n",
        ..ACROSS
    });
    for version in [0, 1] {
        files[1].1[version].clear();
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(check(&files, side).len(), 1, "{side:?}");
    }
}

/// Paths are read in a loop, and only so far.
#[test]
fn a_long_path_is_read() {
    for first in ["crate::", "self::", "m::"] {
        let path = format!("{first}{}", "m::".repeat(2000));
        let call = format!("use {path}z;\nfn h() {{ {path}k(1); }}\n");
        let case = Files {
            files: &[("src/lib.rs", "mod m;\n{C}"), M],
            call: &call,
            at: &[],
            ..ACROSS
        };
        check_files(&[case]);
    }
}
