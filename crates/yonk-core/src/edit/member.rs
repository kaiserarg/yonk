//! Renaming one member whose name is often also that of other things in its
//! own text: an accessor of a JavaScript or TypeScript class, which usually
//! passes on a value of its own name (`get len() { return this.inner.len; }`),
//! and a field of a Rust struct.

use std::ops::Range;

use tree_sitter::Node;

use super::{is_identifier, line_of, EditError, Splice};
use crate::parse::parse_with_tree;
use crate::Language;

/// The members [`rename_member`] takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Member {
    /// `get k() {}`
    Getter,
    /// `set k(v) {}`
    Setter,
    /// `k: T` of a Rust struct.
    Field,
}

/// What `this` is at some place in an accessor.
#[derive(Clone, Copy, PartialEq)]
enum This {
    /// The accessor's own.
    Own,
    /// That of a `function` in it, which may be called with any `this`.
    Unknown,
    /// That of another object or class.
    Other,
}

/// The splices that rename the member `old` declared in `range`, and in an
/// accessor's body every `this.old`. Any other `old` stays: it is a variable,
/// a parameter, a key or another object's property. Fails when `range` doesn't
/// declare exactly one such member, or when a `this.old` may not mean it.
pub fn rename_member(
    lang: Language,
    src: &str,
    range: Range<usize>,
    member: Member,
    old: &str,
    new: &str,
) -> Result<Vec<Splice>, EditError> {
    if !is_identifier(new) {
        return Err(EditError::BadName(new.to_string()));
    }
    let parsed = parse_with_tree(lang, src).map_err(EditError::Parse)?;
    let mut found = Vec::new();
    let mut todo = vec![parsed.tree.root_node()];
    while let Some(node) = todo.pop() {
        if node.end_byte() <= range.start || range.end <= node.start_byte() {
            continue;
        }
        match name_of(node, member, old, src) {
            Some(name) if range.contains(&name.start_byte()) => found.push((node, name)),
            _ => todo.extend(children(node)),
        }
    }
    let (node, name) = match found[..] {
        [one] => one,
        [] => return Err(EditError::NoDefinition(old.to_string())),
        _ => {
            return Err(EditError::MemberUnclear {
                name: old.to_string(),
                line: line_of(src, range.start),
                why: "the lines of the entity declare it more than once",
            })
        }
    };
    let mut at = vec![name.start_byte()];
    if let Some(body) = node.child_by_field_name("body") {
        let uses = own_uses(body, old, src)?;
        if let (Some(first), true) = (uses.iter().min(), has_other_half(node, member, old, src)) {
            return Err(EditError::MemberUnclear {
                name: format!("this.{old}"),
                line: line_of(src, *first),
                why: "it may be the other accessor of that name, which keeps it",
            });
        }
        at.extend(uses);
    }
    at.sort_unstable();
    Ok(at
        .into_iter()
        .map(|at| Splice::new(at..at + old.len(), new))
        .collect())
}

fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.children(&mut cursor).collect()
}

/// The name of `node` if it declares the member `old`, spelled as an
/// identifier.
fn name_of<'t>(node: Node<'t>, member: Member, old: &str, src: &str) -> Option<Node<'t>> {
    let declares = match member {
        Member::Field => node.kind() == "field_declaration",
        Member::Getter => is_accessor(node, "get"),
        Member::Setter => is_accessor(node, "set"),
    };
    let name = node.child_by_field_name("name").filter(|_| declares)?;
    (src.get(name.byte_range()) == Some(old)).then_some(name)
}

fn is_accessor(node: Node, word: &str) -> bool {
    matches!(
        node.kind(),
        "method_definition" | "method_signature" | "abstract_method_signature"
    ) && children(node)
        .iter()
        // The JavaScript grammar reads `static get` before a line break as one.
        .any(|c| !c.is_named() && c.kind().split(' ').next_back() == Some(word))
}

/// Whether the class of the accessor `node` has the setter to its getter, or
/// the getter to its setter.
fn has_other_half(node: Node, member: Member, old: &str, src: &str) -> bool {
    let word = match member {
        Member::Getter => "set",
        Member::Setter => "get",
        Member::Field => return false,
    };
    let is_static = |n: Node| children(n).iter().any(|c| c.kind().starts_with("static"));
    node.parent().is_some_and(|class| {
        children(class).into_iter().any(|other| {
            is_accessor(other, word)
                && is_static(other) == is_static(node)
                && other
                    .child_by_field_name("name")
                    .and_then(|n| src.get(n.byte_range()))
                    .is_some_and(|n| n.trim_matches(['[', ']', '\'', '"', '`', ' ']) == old)
        })
    })
}

/// Where `body` says `this.old` of its own `this`.
fn own_uses(body: Node, old: &str, src: &str) -> Result<Vec<usize>, EditError> {
    let mut out = Vec::new();
    let mut todo = vec![(body, This::Own)];
    while let Some((node, this)) = todo.pop() {
        if this == This::Other {
            continue;
        }
        if let Some(at) = this_member(node, old, src) {
            if this == This::Unknown {
                return Err(EditError::MemberUnclear {
                    name: format!("this.{old}"),
                    line: line_of(src, at),
                    why: "the `this` of a nested function may be another object",
                });
            }
            out.push(at);
        }
        let inside = match node.kind() {
            "function_expression"
            | "function_declaration"
            | "generator_function"
            | "generator_function_declaration" => This::Unknown,
            "method_definition"
            | "field_definition"
            | "public_field_definition"
            | "class_static_block" => This::Other,
            _ => this,
        };
        for child in children(node) {
            // `[this.k]() {}` and `@f(this.k)` are read outside the member.
            let outside = matches!(child.kind(), "computed_property_name" | "decorator");
            todo.push((child, if outside { this } else { inside }));
        }
    }
    Ok(out)
}

/// Where `old` is in `node` if that is `this.old`, also as `this?.old`,
/// `this!.old` or `(this as T).old`.
fn this_member(node: Node, old: &str, src: &str) -> Option<usize> {
    if node.kind() != "member_expression" {
        return None;
    }
    let name = node.child_by_field_name("property")?;
    let mut object = node.child_by_field_name("object")?;
    while matches!(
        object.kind(),
        "parenthesized_expression"
            | "non_null_expression"
            | "as_expression"
            | "satisfies_expression"
    ) {
        let asserted = object.kind() == "non_null_expression";
        object = children(object)
            .into_iter()
            .find(|c| c.is_named() && c.kind() != "comment")?;
        // The grammar reads `a + this!.k` as `(a + this)!.k`: the `!` is that
        // of the last operand.
        while asserted && object.kind() != "parenthesized_expression" {
            let Some(last) = children(object).pop() else {
                break;
            };
            object = last;
        }
    }
    (object.kind() == "this" && src.get(name.byte_range()) == Some(old)).then(|| name.start_byte())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::apply;

    /// Rename `k` to `j` in the accessor or field that `src` marks with `«»`.
    fn renamed(lang: Language, member: Member, marked: &str) -> Result<String, EditError> {
        let start = marked.find('«').unwrap();
        let end = marked.find('»').unwrap() - '«'.len_utf8();
        let src = marked.replace(['«', '»'], "");
        rename_member(lang, &src, start..end, member, "k", "j").map(|s| apply(&src, &s).unwrap())
    }

    /// `body` in a getter `k`, after the rename to `j`.
    fn getter(body: &str) -> Result<String, EditError> {
        let all = renamed(
            Language::TypeScript,
            Member::Getter,
            &format!("class C {{\n«get k() {{ {body} }}»\n}}\n"),
        )?;
        let own = all.strip_prefix("class C {\nget j() { ");
        let own = own.and_then(|rest| rest.strip_suffix(" }\n}\n"));
        Ok(own.unwrap_or_else(|| panic!("{all}")).to_string())
    }

    #[test]
    fn only_this_k_is_the_accessor() {
        let same = [
            "return k;",
            "return this.inner.k;",
            "return other.k + super.k;",
            "return { k: 1, ...k };",
            "const k = f(); return { k };",
            "const { k } = this.inner; return k;",
            "return ((k) => k)(1);",
            "return 'k' + `this.k` /* this.k */;",
            "return this.kk;",
            "let a: k; return a as k;",
            // These have a `this` of their own.
            "return { k() { return this.k; }, get k() { return this.k; } };",
            "return class { k = this.k; static { this.k; } m() { return () => this.k; } };",
            "function k() { return k; } return k();",
        ];
        for body in same {
            assert_eq!(getter(body).as_deref(), Ok(body));
        }
        let changed = [
            ("return this.k;", "return this.j;"),
            ("return this?.k + this!.k;", "return this?.j + this!.j;"),
            (
                "return !this!.k && f(this)!.k;",
                "return !this!.j && f(this)!.k;",
            ),
            ("return (a + this)!.k;", "return (a + this)!.k;"),
            ("return (this as any).k;", "return (this as any).j;"),
            ("return () => this.k.k;", "return () => this.j.k;"),
            ("return `${this.k} k`;", "return `${this.j} k`;"),
            (
                "return { k: this.k, [this.k]() { return this.k; } };",
                "return { k: this.j, [this.j]() { return this.k; } };",
            ),
            (
                "return class extends this.k { [this.k] = this.k; };",
                "return class extends this.j { [this.j] = this.k; };",
            ),
        ];
        for (body, want) in changed {
            assert_eq!(getter(body).as_deref(), Ok(want));
        }
    }

    #[test]
    fn an_unclear_this_is_refused() {
        for body in [
            "return function () { return this.k; };",
            "function f() { return () => this.k; } return f.call(this);",
            "return xs.map(function* () { yield this.k; }, this);",
        ] {
            let got = getter(body);
            assert!(
                matches!(got, Err(EditError::MemberUnclear { line: 2, .. })),
                "{body}: {got:?}"
            );
        }
        // `this.k` of a pair may be the half that keeps its name.
        let pair = |other: &str| {
            let src =
                format!("class C {{\n{other}\n«set k(k) {{ if (this.k !== k) f(k); }}»\n}}\n");
            renamed(Language::JavaScript, Member::Setter, &src)
        };
        for other in ["get k() {}", "get 'k'() {}"] {
            let got = pair(other);
            let Err(err @ EditError::MemberUnclear { line: 3, .. }) = got else {
                panic!("{other}: {got:?}");
            };
            assert!(err.to_string().contains("nothing was written"), "{err}");
        }
        for other in ["static get k() {}", "get other() {}", "set other(k) {}"] {
            let want = format!("class C {{\n{other}\nset j(k) {{ if (this.j !== k) f(k); }}\n}}\n");
            assert_eq!(pair(other), Ok(want));
        }
    }

    #[test]
    fn exactly_one_declaration_is_renamed() {
        let js = Language::JavaScript;
        assert_eq!(
            renamed(
                js,
                Member::Setter,
                "class C {\n«get k() {} set k(v) {}»\n}\n"
            )
            .unwrap(),
            "class C {\nget k() {} set j(v) {}\n}\n"
        );
        let twice = "class C {\n«get k() {} static get k() {}»\n}\n";
        let got = renamed(js, Member::Getter, twice);
        assert!(
            matches!(got, Err(EditError::MemberUnclear { .. })),
            "{got:?}"
        );
        for none in [
            "class C {\n«get 'k'() { k; }»\n}\n",
            "class C {\n«k() {}»\n}\n",
        ] {
            let got = renamed(js, Member::Getter, none);
            assert_eq!(got, Err(EditError::NoDefinition("k".into())), "{none}");
        }
        assert_eq!(
            renamed(
                Language::from_path("a.rs".as_ref()).unwrap(),
                Member::Field,
                "struct S {\n«#[serde(alias = \"k\", with = k)]\nk: k::K<{ k }>,»\nl: k,\n}\n"
            )
            .unwrap(),
            "struct S {\n#[serde(alias = \"k\", with = k)]\nj: k::K<{ k }>,\nl: k,\n}\n"
        );
    }
}
