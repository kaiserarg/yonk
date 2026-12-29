//! Rust contracts (bead yonk-bro7).
//!
//! - A function or method (`fn`, a trait's `fn` without a body): its
//!   parameters by type only, since Rust callers pass arguments by position
//!   (`self` and its form count), its generics and `where` clause, and its
//!   return: the return type together with `async`, `const`, `unsafe` and
//!   `extern` (an `async fn` returns a future).
//! - Types, including aliases, track their type parameters and `where` clauses.
//! - A `struct` or `union`: its fields that are visible outside the item
//!   (`pub`, `pub(crate)`, `pub(super)`, `pub(in ..)`), tuple fields named
//!   `0`, `1`, ... Every field of a struct is required, since a struct
//!   literal must set them all; a union's never is.
//! - An `enum`: its variants, each required, since a `match` must cover
//!   them all (an added variant breaks exhaustive matches elsewhere).
//! - A `trait`: its methods, associated types and associated consts, keyed
//!   by their signature; one without a default is required, since every
//!   implementation must provide it. A method's parameters are also its own
//!   contract (`Store.get`), so a changed required method is reported on
//!   both: implementations and callers both break.
//! - `const`, `static`, `mod`, `macro_rules!`: removal, rename and
//!   visibility only.
//!
//! Visibility: `pub` is above `pub(crate)`/`pub(super)`/`pub(in ..)`, which
//! is above private (or `pub(self)`). Members of a trait and of a trait
//! `impl` are as visible as the trait. An inherent `impl` and `mod` block's
//! members are read with their own visibility. An `impl` block itself is no
//! contract: the type's own item is.

use tree_sitter::Node;

use super::{head, named_children, push, squash, text, tokens, Contract, Field, Shape};

const PUBLIC: u8 = 2;
const CRATE: u8 = 1;
const PRIVATE: u8 = 0;

/// Where an item sits: at the top or in a `mod` or inherent `impl` (`None`,
/// its own visibility counts), or in a trait or trait `impl` (`Some`).
type Inherited = Option<u8>;

/// One item of a file, `mod` body, `impl` or trait body.
pub(super) fn item(node: Node, src: &str, inherited: Inherited, out: &mut Vec<Contract>) {
    let exposure = inherited.unwrap_or_else(|| visibility(node, src));
    let name = node.child_by_field_name("name");
    match node.kind() {
        "function_item" | "function_signature_item" => {
            if let Some(name) = name {
                let h = head(node, node.child_by_field_name("body"), src);
                push(out, name, src, h, exposure, callable(node, src));
            }
        }
        "struct_item" | "union_item" => {
            let Some(name) = name else { return };
            let body = node.child_by_field_name("body");
            let h = head(node, body, src);
            let required = node.kind() == "struct_item";
            let fields = body.map_or_else(Vec::new, |b| fields(b, src, required));
            push(out, name, src, h, exposure, Shape::Fields(fields));
            if let Some(c) = out.last_mut() {
                c.generics = type_generics(node, src);
            }
        }
        "enum_item" => {
            let Some(name) = name else { return };
            let body = node.child_by_field_name("body");
            let h = head(node, body, src);
            let variants = body.map_or_else(Vec::new, |b| variants(b, src));
            push(out, name, src, h, exposure, Shape::Fields(variants));
            if let Some(c) = out.last_mut() {
                c.generics = type_generics(node, src);
            }
        }
        "trait_item" => {
            let Some(name) = name else { return };
            let body = node.child_by_field_name("body");
            let h = head(node, body, src);
            let mut members = Vec::new();
            for m in body.map(named_children).unwrap_or_default() {
                if let Some(f) = trait_member(m, src) {
                    members.push(f);
                }
                item(m, src, Some(exposure), out);
            }
            push(out, name, src, h, exposure, Shape::Fields(members));
            if let Some(c) = out.last_mut() {
                c.generics = type_generics(node, src);
            }
        }
        "impl_item" => {
            // A trait impl's methods are as public as the trait; we can't
            // see the trait's own visibility here, so call them public.
            let inherited = node.child_by_field_name("trait").map(|_| PUBLIC);
            if let Some(body) = node.child_by_field_name("body") {
                for m in named_children(body) {
                    item(m, src, inherited, out);
                }
            }
        }
        "mod_item" => {
            let Some(name) = name else { return };
            let body = node.child_by_field_name("body");
            let h = head(node, body, src);
            push(out, name, src, h, exposure, Shape::Value);
            for m in body.map(named_children).unwrap_or_default() {
                item(m, src, None, out);
            }
        }
        "const_item" | "static_item" => {
            if let Some(name) = name {
                let h = head(node, node.child_by_field_name("value"), src);
                push(out, name, src, h, exposure, Shape::Value);
            }
        }
        "type_item" | "associated_type" => {
            if let Some(name) = name {
                let h = head(node, None, src);
                push(out, name, src, h, exposure, Shape::Value);
                if node.kind() == "type_item" {
                    if let Some(c) = out.last_mut() {
                        c.generics = type_generics(node, src);
                    }
                }
            }
        }
        "macro_definition" => {
            if let Some(name) = name {
                let h = format!("macro_rules! {}", text(name, src));
                push(out, name, src, h, PUBLIC, Shape::Value);
            }
        }
        _ => {}
    }
}

fn type_generics(node: Node, src: &str) -> Option<String> {
    let parts: Vec<_> = node
        .child_by_field_name("type_parameters")
        .into_iter()
        .chain(
            named_children(node)
                .into_iter()
                .filter(|ch| ch.kind() == "where_clause"),
        )
        .map(|ch| tokens(ch, src))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" ; "))
}

/// `pub` -> public, `pub(crate)` and the like -> crate, none or
/// `pub(self)` -> private.
fn visibility(node: Node, src: &str) -> u8 {
    let mut c = node.walk();
    let vis = node
        .children(&mut c)
        .find(|ch| ch.kind() == "visibility_modifier");
    match vis.map(|v| squash(text(v, src)).replace(' ', "")) {
        None => PRIVATE,
        Some(v) if v == "pub" => PUBLIC,
        Some(v) if v == "pub(self)" => PRIVATE,
        Some(_) => CRATE,
    }
}

/// Parameters (by type) and return of a `fn`.
fn callable(f: Node, src: &str) -> Shape {
    let mut params = Vec::new();
    if let Some(tp) = f.child_by_field_name("type_parameters") {
        params.push(tokens(tp, src));
    }
    let mut c = f.walk();
    let wheres: Vec<Node> = f
        .children(&mut c)
        .filter(|ch| ch.kind() == "where_clause")
        .collect();
    for w in wheres {
        params.push(tokens(w, src));
    }
    if let Some(ps) = f.child_by_field_name("parameters") {
        for p in named_children(ps) {
            let t = match p.kind() {
                // `mut x: T` and `x: T` take the same argument.
                "parameter" => p.child_by_field_name("type").map(|t| tokens(t, src)),
                "attribute_item" => None,
                _ => Some(tokens(p, src)),
            };
            params.extend(t);
        }
    }
    let mut c = f.walk();
    let modifiers = f
        .children(&mut c)
        .find(|ch| ch.kind() == "function_modifiers")
        .map(|m| tokens(m, src));
    let ret_ty = f
        .child_by_field_name("return_type")
        .map(|r| format!("-> {}", tokens(r, src)));
    let ret = match (modifiers, ret_ty) {
        (None, None) => None,
        (Some(m), None) => Some(m),
        (None, Some(r)) => Some(r),
        (Some(m), Some(r)) => Some(format!("{m} {r}")),
    };
    Shape::Callable { params, ret }
}

/// Visible fields of a struct or union body, named or tuple.
fn fields(body: Node, src: &str, required: bool) -> Vec<Field> {
    let mut out = Vec::new();
    if body.kind() == "ordered_field_declaration_list" {
        // `(pub u8, String)`: each type, with the visibility just before it.
        let mut vis = PRIVATE;
        let mut index = 0usize;
        let mut c = body.walk();
        for ch in body.named_children(&mut c) {
            match ch.kind() {
                "visibility_modifier" => {
                    vis = if squash(text(ch, src)).replace(' ', "") == "pub(self)" {
                        PRIVATE
                    } else {
                        CRATE
                    };
                }
                "attribute_item" | "line_comment" | "block_comment" => {}
                _ => {
                    if vis > PRIVATE {
                        let ty = tokens(ch, src);
                        out.push(Field {
                            name: index.to_string(),
                            key: format!("{index} : {ty}"),
                            shown: format!("{index}: {}", squash(text(ch, src))),
                            required,
                        });
                    }
                    vis = PRIVATE;
                    index += 1;
                }
            }
        }
        return out;
    }
    for f in named_children(body) {
        if f.kind() != "field_declaration" || visibility(f, src) == PRIVATE {
            continue;
        }
        let Some(name) = f.child_by_field_name("name") else {
            continue;
        };
        let ty = f
            .child_by_field_name("type")
            .map_or_else(String::new, |t| tokens(t, src));
        let name = text(name, src);
        out.push(Field {
            name: name.to_string(),
            key: format!("{name} : {ty}"),
            shown: squash(text(f, src)),
            required,
        });
    }
    out
}

/// The variants of an enum body; every one is required.
fn variants(body: Node, src: &str) -> Vec<Field> {
    named_children(body)
        .into_iter()
        .filter(|v| v.kind() == "enum_variant")
        .filter_map(|v| {
            let name = v.child_by_field_name("name")?;
            Some(Field {
                name: text(name, src).to_string(),
                key: tokens(v, src),
                shown: squash(text(v, src)),
                required: true,
            })
        })
        .collect()
}

/// A trait member as a field: methods keyed by their signature, associated
/// types and consts by their declaration; required when it has no default.
fn trait_member(m: Node, src: &str) -> Option<Field> {
    let name = text(m.child_by_field_name("name")?, src).to_string();
    let required = match m.kind() {
        "function_signature_item" => true,
        "function_item" => false,
        // The grammar reads no default for an associated type (unstable).
        "associated_type" => true,
        "const_item" => m.child_by_field_name("value").is_none(),
        _ => return None,
    };
    let key = match m.kind() {
        "function_signature_item" | "function_item" => match callable(m, src) {
            Shape::Callable { params, ret } => {
                format!(
                    "{name} ( {} ) {}",
                    params.join(" , "),
                    ret.unwrap_or_default()
                )
            }
            _ => name.clone(),
        },
        _ => tokens(m, src),
    };
    let shown = head(m, m.child_by_field_name("body"), src);
    Some(Field {
        name,
        key,
        shown,
        required,
    })
}

#[cfg(test)]
mod tests {
    use crate::headsup::contract::{contract_changes, ContractKind, ContractKind::*};

    type Case = (
        &'static str,
        &'static str,
        &'static str,
        &'static [(&'static str, ContractKind)],
    );

    const LONG_BODY: &str = "{\n    let mut total = 0;\n    for i in items {\n        total += i.price * i.qty;\n    }\n    total\n}\n";

    /// (case, base, tip, expected changes)
    const CASES: &[Case] = &[
        (
            "struct parameter",
            "pub struct S<T> {}\n",
            "pub struct S<T, U> {}\n",
            &[("S", Params)],
        ),
        (
            "struct bound",
            "pub struct S<T> {}\n",
            "pub struct S<T: Clone> {}\n",
            &[("S", Params)],
        ),
        (
            "struct where",
            "pub struct S<T> {}\n",
            "pub struct S<T> where T: Copy {}\n",
            &[("S", Params)],
        ),
        (
            "tuple where",
            "pub struct S<T>(pub T);\n",
            "pub struct S<T>(pub T) where T: Copy;\n",
            &[("S", Params)],
        ),
        (
            "enum parameter",
            "pub enum E<T> { A(T) }\n",
            "pub enum E<T, U> { A(T) }\n",
            &[("E", Params)],
        ),
        (
            "trait parameter",
            "pub trait T { fn f(); }\n",
            "pub trait T<A> { fn f(); }\n",
            &[("T", Params)],
        ),
        (
            "alias parameter",
            "pub type R<T> = T;\n",
            "pub type R<T, X> = T;\n",
            &[("R", Params)],
        ),
        (
            "union bound",
            "pub union U<T> { pub x: T }\n",
            "pub union U<T: Copy> { pub x: T }\n",
            &[("U", Params)],
        ),
        (
            "lifetime and field",
            "pub struct S { pub a: &'static str }\n",
            "pub struct S<'a> { pub a: &'a str }\n",
            &[("S", Params), ("S", Fields)],
        ),
        (
            "generic formatting",
            "pub struct S<T,U> {}\n",
            "pub struct S< T /*x*/, U > {}\n",
            &[],
        ),
        (
            "param added",
            "pub fn f(a: u8) -> u8 {\n    a\n}\n",
            "pub fn f(a: u8, b: u8) -> u8 {\n    a + b\n}\n",
            &[("f", Params)],
        ),
        (
            "param retyped",
            "pub fn f(a: u8) {}\n",
            "pub fn f(a: &str) {}\n",
            &[("f", Params)],
        ),
        (
            "param renamed or made mut is no change",
            "pub fn f(a: u8) -> u8 {\n    a\n}\n",
            "pub fn f(mut b: u8) -> u8 {\n    b += 1;\n    b\n}\n",
            &[],
        ),
        (
            "generics and where clause",
            "pub fn f<T>(a: T) {}\n",
            "pub fn f<T>(a: T) where T: Clone {}\n",
            &[("f", Params)],
        ),
        (
            "return type",
            "pub fn f() -> u8 {\n    1\n}\n",
            "pub fn f() -> Result<u8, E> {\n    Ok(1)\n}\n",
            &[("f", ReturnType)],
        ),
        (
            "made async",
            "pub fn f() -> u8 {\n    1\n}\n",
            "pub async fn f() -> u8 {\n    1\n}\n",
            &[("f", ReturnType)],
        ),
        (
            "method self taken by value",
            "pub struct S;\n\nimpl S {\n    pub fn get(&self) -> u8 {\n        1\n    }\n}\n",
            "pub struct S;\n\nimpl S {\n    pub fn get(self) -> u8 {\n        1\n    }\n}\n",
            &[("S.get", Params)],
        ),
        (
            "trait impl method",
            "impl fmt::Display for S {\n    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {\n        Ok(())\n    }\n}\n",
            "impl fmt::Display for S {\n    fn fmt(&self, f: &mut fmt::Formatter) -> io::Result<()> {\n        Ok(())\n    }\n}\n",
            &[("fmt::Display for S.fmt", ReturnType)],
        ),
        (
            "struct field added",
            "pub struct S {\n    pub a: u8,\n}\n",
            "pub struct S {\n    pub a: u8,\n    pub b: u8,\n}\n",
            &[("S", Fields)],
        ),
        (
            "struct field retyped",
            "pub struct S {\n    pub a: u8,\n    pub b: String,\n}\n",
            "pub struct S {\n    pub a: u64,\n    pub b: String,\n}\n",
            &[("S", Fields)],
        ),
        (
            "struct field made private",
            "pub struct S {\n    pub a: u8,\n    pub b: u8,\n}\n",
            "pub struct S {\n    pub a: u8,\n    b: u8,\n}\n",
            &[("S", Fields)],
        ),
        (
            "private field added is not seen",
            "pub struct S {\n    pub a: u8,\n}\n",
            "pub struct S {\n    pub a: u8,\n    cache: u8,\n}\n",
            &[],
        ),
        (
            "tuple struct field retyped",
            "pub struct T(pub u8, String);\n",
            "pub struct T(pub u16, String);\n",
            &[("T", Fields)],
        ),
        (
            "enum variant added",
            "pub enum E {\n    A,\n    B(u8),\n}\n",
            "pub enum E {\n    A,\n    B(u8),\n    C,\n}\n",
            &[("E", Fields)],
        ),
        (
            "enum variant payload changed",
            "pub enum E {\n    A,\n    B(u8),\n}\n",
            "pub enum E {\n    A,\n    B(u8, u8),\n}\n",
            &[("E", Fields)],
        ),
        (
            "trait required method added",
            "pub trait T {\n    fn a(&self) -> u8;\n}\n",
            "pub trait T {\n    fn a(&self) -> u8;\n    fn b(&self);\n}\n",
            &[("T", Fields)],
        ),
        (
            "trait provided method added",
            "pub trait T {\n    fn a(&self) -> u8;\n}\n",
            "pub trait T {\n    fn a(&self) -> u8;\n    fn b(&self) {}\n}\n",
            &[],
        ),
        (
            "trait method retyped",
            "pub trait T {\n    fn a(&self) -> u8;\n}\n",
            "pub trait T {\n    fn a(&self) -> u16;\n}\n",
            &[("T", Fields), ("T.a", ReturnType)],
        ),
        (
            "visibility narrowed",
            "pub fn f() {}\n",
            "pub(crate) fn f() {}\n",
            &[("f", Visibility)],
        ),
        (
            "visibility widened is no change",
            "fn f() {}\n",
            "pub fn f() {}\n",
            &[],
        ),
        (
            "const retyped is no contract change",
            "pub const N: usize = 1;\n",
            "pub const N: usize = 2;\n",
            &[],
        ),
        (
            "removed",
            "pub fn a() -> u8 {\n    1\n}\n\npub fn gone() -> &'static str {\n    \"unique body\"\n}\n",
            "pub fn a() -> u8 {\n    1\n}\n",
            &[("gone", Removed)],
        ),
        (
            "nested module function",
            "pub mod m {\n    pub fn f(a: u8) {}\n}\n",
            "pub mod m {\n    pub fn f(a: u8, b: u8) {}\n}\n",
            &[("m.f", Params)],
        ),
        (
            "body only",
            "pub fn f(a: u8) -> u8 {\n    a\n}\n",
            "pub fn f(a: u8) -> u8 {\n    let b = a * 2;\n    b\n}\n",
            &[],
        ),
        (
            "comments and formatting only",
            "pub fn f(a: u8, b: String) -> u8 {\n    a\n}\n",
            "/// Docs.\npub fn f(\n    a: u8, // the a\n    b: String,\n) -> u8 {\n    a\n}\n",
            &[],
        ),
    ];

    fn kinds(base: &str, tip: &str) -> Vec<(String, ContractKind)> {
        contract_changes("lib.rs", base, tip, None)
            .unwrap_or_else(|e| match e {})
            .into_iter()
            .map(|c| (c.entity, c.kind))
            .collect()
    }

    #[test]
    fn rust() {
        let mut failed = Vec::new();
        for (name, base, tip, expected) in CASES {
            let got = kinds(base, tip);
            let want: Vec<(String, ContractKind)> =
                expected.iter().map(|(n, k)| (n.to_string(), *k)).collect();
            if got != want {
                failed.push(format!("{name}: got {got:?}, want {want:?}"));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn renamed_names_the_new_entity() {
        let got = contract_changes(
            "lib.rs",
            &format!("pub fn compute_total(items: &[Item]) -> u32 {LONG_BODY}"),
            &format!("pub fn sum_items(items: &[Item]) -> u32 {LONG_BODY}"),
            None,
        )
        .unwrap_or_else(|e| match e {});
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].kind, Renamed);
        assert_eq!(got[0].entity, "compute_total");
        assert_eq!(got[0].new_name.as_deref(), Some("sum_items"));
    }

    #[test]
    fn generic_signatures() {
        let got = contract_changes(
            "lib.rs",
            "pub struct S<T> {}\n",
            "pub struct S<T, U> {}\n",
            None,
        )
        .unwrap_or_else(|e| match e {});
        let [change] = got.as_slice() else {
            panic!("{got:?}")
        };
        assert_eq!(change.kind, Params);
        assert_eq!(change.before.as_deref(), Some("pub struct S<T> {}"));
        assert_eq!(change.after.as_deref(), Some("pub struct S<T, U> {}"));
        assert_eq!(change.fields, None);
    }

    #[test]
    fn signatures() {
        let got = contract_changes(
            "lib.rs",
            "pub struct S {\n    pub a: u8,\n}\n\npub fn f(\n    a: u8,\n) -> u8 {\n    a\n}\n",
            "pub struct S {\n    pub a: u16,\n}\n\npub fn f(\n    a: u8,\n    b: u8,\n) -> u8 {\n    a\n}\n",
            None,
        )
        .unwrap_or_else(|e| match e {});
        let sigs: Vec<(Option<&str>, Option<&str>)> = got
            .iter()
            .map(|c| (c.before.as_deref(), c.after.as_deref()))
            .collect();
        assert_eq!(
            sigs,
            [
                (
                    Some("pub struct S { pub a: u8 }"),
                    Some("pub struct S { pub a: u16 }")
                ),
                (
                    Some("pub fn f( a: u8, ) -> u8"),
                    Some("pub fn f( a: u8, b: u8, ) -> u8")
                ),
            ]
        );
    }

    #[test]
    fn syntax_error_gives_nothing() {
        for (base, tip) in [
            ("pub fn f(a: u8) {}\n", "pub fn f(a: u8 {\n"),
            ("pub fn f(a: u8 {\n", "pub fn f() {}\n"),
            ("\u{0}\u{ffff}(((", "]]]"),
        ] {
            assert_eq!(contract_changes("lib.rs", base, tip, None), Ok(vec![]));
        }
    }
}
