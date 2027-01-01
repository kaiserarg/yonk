//! Resolve `<path>::<name>` to the byte span of one entity, for the
//! commands that write code by entity (`yonk edit`, `yonk refactor`).
//!
//! The span is exactly what `yonk show` prints: the entity's whole lines,
//! leading doc comments, decorators and attributes included, so an agent can
//! `yonk show` a function, change it and hand it back to `yonk edit
//! replace`. Lookup is `yonk show`'s: the full name (`Counter.inc`) first,
//! then its last part (`inc`) when that is unique. A last part also
//! counts the repeats the parser numbers (`Counter.inc#2`, an overload), so it
//! never picks the first of several to write over.
//!
//! The full name `Counter.inc` is the key of the first one, and resolves to
//! it; [`Resolved::repeats`] then lists all of them, so a command can refuse
//! a name that may have meant the whole set. `Counter.inc#1`, or `inc#1` when
//! that is unique, means the first of several and nothing else. It is only a
//! way to ask: the merge engine and claims still key that one `Counter.inc`,
//! and an entity whose own key ends in `#1` wins.

use std::ops::Range;
use std::path::Path;

use yonk_core::edit::Member;
use yonk_core::{EntityKind, Language};

use crate::outline::{self, Item, Outline};
use crate::show::{self, Lookup};

/// One resolved entity.
#[derive(Debug, Clone)]
pub(crate) struct Resolved {
    pub lang: Language,
    /// What `yonk edit` prints as its kind: `outline`'s label (`fn`, or
    /// `interface` or `enum` for a TypeScript type the merge keys as a
    /// class). Display only.
    pub label: &'static str,
    /// Full name, as the merge engine and claims key it (`Counter.inc`).
    pub name: String,
    /// The identifier its definition spells (`inc`).
    pub ident: String,
    /// Set when the key has a word before `ident` that says what it is.
    pub member: Option<Member>,
    /// Byte range of its lines, final newline included.
    pub range: Range<usize>,
    /// 1-based first and last line.
    pub start: usize,
    pub end: usize,
    /// When the name asked for is the full name of the first of several
    /// definitions (overloads, a property and its setter): the unambiguous
    /// key (`f#1`, `f#2`), first line and last line of each, in file order.
    /// Empty when the name can only mean this entity.
    pub repeats: Vec<(String, usize, usize)>,
}

/// Why a name did not resolve. The `Display` text is ready for an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResolveError {
    Unsupported(String),
    Unparsed(String),
    Missing {
        name: String,
        closest: Vec<String>,
    },
    Ambiguous {
        name: String,
        candidates: Vec<String>,
    },
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::Unsupported(path) => {
                write!(f, "{path}: unsupported language, no entities to edit")
            }
            ResolveError::Unparsed(msg) => write!(f, "{msg}"),
            ResolveError::Missing { name, closest } if closest.is_empty() => {
                write!(f, "no entity `{name}`")
            }
            ResolveError::Missing { name, closest } => {
                write!(f, "no entity `{name}`; closest: {}", closest.join(", "))
            }
            ResolveError::Ambiguous { name, candidates } => {
                write!(
                    f,
                    "`{name}` is ambiguous; use one of: {}",
                    candidates.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for ResolveError {}

/// Split `<path>::<name>` at the first `::`, as a name may hold one
/// (`run.Cmd::A`); `None` when either half is empty.
pub(crate) fn split_target(target: &str) -> Option<(&str, &str)> {
    target
        .split_once("::")
        .filter(|(p, n)| !p.is_empty() && !n.is_empty())
}

/// Resolve `name` in `src`, the contents of `path` (whose extension picks
/// the language). Parses once.
pub(crate) fn resolve(path: &str, src: &str, name: &str) -> Result<Resolved, ResolveError> {
    let Some(lang) = Language::from_path(Path::new(path)) else {
        return Err(ResolveError::Unsupported(path.to_string()));
    };
    let items = match outline::outline(Some(lang), src) {
        Outline::Entities { items, .. } => items,
        Outline::Unparsed { error, .. } => {
            return Err(ResolveError::Unparsed(format!(
                "{path}: {error}; fix it before editing by entity"
            )))
        }
        Outline::Unsupported { .. } => return Err(ResolveError::Unsupported(path.to_string())),
    };
    let all = show::flat(&items);
    let hits = match show::lookup(Some(lang), &all, name) {
        Lookup::Found(item) => return Ok(resolved(lang, item, repeats(&all, item))),
        Lookup::Ambiguous(items) => items,
        Lookup::Missing => first_of_several(lang, &all, name),
    };
    match hits[..] {
        [] => Err(ResolveError::Missing {
            name: name.to_string(),
            closest: show::closest(&all, name, 5),
        }),
        // Asked for as `#1`, so it can only mean this one.
        [item] => Ok(resolved(lang, item, Vec::new())),
        _ => Err(ResolveError::Ambiguous {
            name: name.to_string(),
            candidates: hits
                .iter()
                .map(|i| format!("{path}::{}", sole_key(&all, i)))
                .collect(),
        }),
    }
}

/// Whether `i` is a later definition of `first`: the parser numbers those
/// `#2`, `#3` and so on.
fn is_repeat(i: &Item, first: &Item) -> bool {
    i.kind == first.kind
        && i.name
            .strip_prefix(first.name.as_str())
            .and_then(|rest| rest.strip_prefix('#'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `item` is the first of several definitions.
fn repeated(all: &[&Item], item: &Item) -> bool {
    all.iter().any(|i| is_repeat(i, item))
}

/// The key that means only `item`: `f#1` for the first of several.
fn sole_key(all: &[&Item], item: &Item) -> String {
    if repeated(all, item) {
        format!("{}#1", item.name)
    } else {
        item.name.clone()
    }
}

/// [`Resolved::repeats`] of `first`.
fn repeats(all: &[&Item], first: &Item) -> Vec<(String, usize, usize)> {
    if !repeated(all, first) {
        return Vec::new();
    }
    all.iter()
        .filter(|i| std::ptr::eq(**i, first) || is_repeat(i, first))
        .map(|i| (sole_key(all, i), i.start, i.end))
        .collect()
}

/// What `f#1` means: what `f` does, but only the first of several. None for
/// any other name.
fn first_of_several<'a>(lang: Language, all: &[&'a Item], name: &str) -> Vec<&'a Item> {
    let Some(name) = name.strip_suffix("#1") else {
        return Vec::new();
    };
    let mut hits = match show::lookup(Some(lang), all, name) {
        Lookup::Found(item) => vec![item],
        Lookup::Ambiguous(items) => items,
        Lookup::Missing => Vec::new(),
    };
    hits.retain(|i| repeated(all, i));
    hits
}

/// The identifier in a member's name. An accessor's key says which one it is
/// (`C.get k`, `C.set k`), and so does a Rust field's (`S.field k`): none of
/// these spells more than `k`.
fn own_word(item: &Item) -> (&str, Option<Member>) {
    let word = item.word();
    if item.kind != EntityKind::Method {
        return (word, None);
    }
    [
        ("get ", Member::Getter),
        ("set ", Member::Setter),
        ("field ", Member::Field),
    ]
    .into_iter()
    .find_map(|(prefix, member)| Some((word.strip_prefix(prefix)?, Some(member))))
    .unwrap_or((word, None))
}

fn resolved(lang: Language, item: &Item, repeats: Vec<(String, usize, usize)>) -> Resolved {
    let (ident, member) = own_word(item);
    Resolved {
        lang,
        label: item.label,
        name: item.name.clone(),
        ident: ident.to_string(),
        member,
        range: item.bytes.clone(),
        start: item.start,
        end: item.end,
        repeats,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_members_and_reports_misses() {
        let src = "class Counter {\n  inc() {\n    return 1;\n  }\n}\n\nfunction add(a: number) {\n  return a;\n}\n";
        let r = resolve("a.ts", src, "inc").unwrap();
        assert_eq!(r.name, "Counter.inc");
        assert_eq!(r.ident, "inc");
        assert_eq!(&src[r.range.clone()], "  inc() {\n    return 1;\n  }\n");
        assert_eq!((r.start, r.end), (2, 4));
        let r = resolve("a.ts", src, "add").unwrap();
        assert_eq!(r.label, "fn");
        assert!(matches!(
            resolve("a.ts", src, "ad"),
            Err(ResolveError::Missing { closest, .. }) if closest.contains(&"add".to_string())
        ));
        assert!(matches!(
            resolve("a.txt", src, "add"),
            Err(ResolveError::Unsupported(_))
        ));
        assert!(matches!(
            resolve("a.py", "def f(:\n", "f"),
            Err(ResolveError::Unparsed(_))
        ));
    }

    #[test]
    fn split_target_needs_both_halves() {
        assert_eq!(split_target("a.ts::f"), Some(("a.ts", "f")));
        assert_eq!(split_target("a.ts::"), None);
        assert_eq!(split_target("a.ts"), None);
    }

    /// The names an ambiguous `query` could mean in `src`.
    fn refused(path: &str, src: &str, query: &str) -> Vec<String> {
        match resolve(path, src, query) {
            Err(ResolveError::Ambiguous { candidates, .. }) => candidates,
            other => panic!("`{query}` gave {other:?}"),
        }
    }

    #[test]
    fn bare_name_of_an_overload_set_is_refused() {
        let src = "class C {\n  f(a: string): void;\n  f(a: any) {}\n}\n";
        assert_eq!(refused("a.ts", src, "f"), ["a.ts::C.f#1", "a.ts::C.f#2"]);
        for (name, line) in [
            ("C.f", 2),
            ("C.f#1", 2),
            ("f#1", 2),
            ("C.f#2", 3),
            ("f#2", 3),
        ] {
            let r = resolve("a.ts", src, name).unwrap();
            assert_eq!((r.start, r.end), (line, line), "{name}");
        }
    }

    #[test]
    fn candidates_include_numbered_keys() {
        let src = "class A:\n    def m(self): pass\nclass B:\n    def m(self): pass\n    def m(self, a): pass\n";
        assert_eq!(
            refused("a.py", src, "m"),
            ["a.py::A.m", "a.py::B.m#1", "a.py::B.m#2"]
        );
        // Only `B.m` has a first of several.
        assert_eq!(resolve("a.py", src, "m#1").unwrap().start, 4);
        let src = src.replacen("class B", "    def m(self, a): pass\nclass B", 1);
        assert_eq!(refused("a.py", &src, "m#1"), ["a.py::A.m#1", "a.py::B.m#1"]);
    }

    #[test]
    fn repeated_accessors_are_refused_within_their_class() {
        let src = "class C {\n  get x() { return 1; }\n  static get x() { return 2; }\n}\nclass D {\n  get x() { return 3; }\n}\n";
        assert_eq!(
            refused("a.ts", src, "C.x"),
            ["a.ts::C.get x#1", "a.ts::C.get x#2"]
        );
        for name in ["C.get x#1", "C.x#1", "x#1"] {
            let first = resolve("a.ts", src, name).unwrap();
            assert_eq!((first.name.as_str(), first.start), ("C.get x", 2), "{name}");
        }
        assert_eq!(resolve("a.ts", src, "D.x").unwrap().name, "D.get x");
        assert_eq!(refused("a.ts", src, "x").len(), 3);
    }

    #[test]
    fn number_one_is_the_first_of_several() {
        let src = "function f(a: string): void;\nfunction f(a: number): void;\nfunction f(a: any) {\n  g();\n}\nfunction g() {}\n";
        let all = [("f#1", 1, 1), ("f#2", 2, 2), ("f#3", 3, 5)];
        let bare = resolve("a.ts", src, "f").unwrap();
        assert_eq!((bare.start, bare.end), (1, 1));
        assert_eq!(bare.repeats, all.map(|(k, a, b)| (k.to_string(), a, b)));
        for (key, start, end) in all {
            let r = resolve("a.ts", src, key).unwrap();
            assert_eq!((r.start, r.end), (start, end), "{key}");
            assert!(r.repeats.is_empty(), "{key}: {:?}", r.repeats);
        }
        assert_eq!(resolve("a.ts", src, "f#1").unwrap().name, "f");
        assert!(resolve("a.ts", src, "g").unwrap().repeats.is_empty());
        for name in ["g#1", "f#4", "#1", "f#1#1", "f#2#1"] {
            let got = resolve("a.ts", src, name);
            assert!(
                matches!(&got, Err(ResolveError::Missing { name: n, .. }) if n == name),
                "{name}: {got:?}"
            );
        }
    }

    /// The key is shared by two kinds, and only one of them repeats.
    #[test]
    fn number_one_of_a_name_two_kinds_share() {
        let src = "interface f {}\nfunction f(a: string): void;\nfunction f(a: any) {}\n";
        assert_eq!(refused("a.ts", src, "f"), ["a.ts::f", "a.ts::f#1"]);
        assert_eq!(resolve("a.ts", src, "f#1").unwrap().start, 2);
        let src = format!("{src}interface f {{}}\n");
        assert_eq!(refused("a.ts", &src, "f#1").len(), 2);
    }

    /// A `#` of the name's own is not the parser's number.
    #[test]
    fn number_in_a_quoted_member_is_its_name() {
        let src = "class C {\n  a() {}\n  \"a#1\"() {}\n  \"a#2\"() {}\n}\n";
        let a = resolve("a.ts", src, "C.a").unwrap();
        assert_eq!((a.start, a.repeats), (2, vec![]));
        assert!(matches!(
            resolve("a.ts", src, "C.a#1"),
            Err(ResolveError::Missing { .. })
        ));
    }

    #[test]
    fn private_member_is_not_a_number() {
        let src = "class C {\n  #x() {}\n  x() {}\n}\n";
        assert_eq!(resolve("a.ts", src, "#x").unwrap().name, "C.#x");
        let x = resolve("a.ts", src, "x").unwrap();
        assert_eq!((x.name.as_str(), x.repeats), ("C.x", vec![]));
        let src = "class C {\n  #x() {}\n  #1() {}\n}\n";
        assert!(resolve("a.ts", src, "x#1").is_err());
    }
}

/// Generated files whose entities and lines are known while they are
/// written, so the expected answer never comes from the outline or from
/// `show`.
#[cfg(test)]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;
    use std::collections::{BTreeMap, BTreeSet};

    /// At least 256 cases; a larger `PROPTEST_CASES` raises it.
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

    // ---- files ----

    /// A class, or a function with its overloads.
    #[derive(Debug, Clone)]
    struct Node {
        class: bool,
        name: &'static str,
        doc: bool,
        deco: bool,
        /// A comment and a blank line above it: not part of it.
        detached: bool,
        overloads: usize,
        parts: Vec<Node>,
    }

    /// Few names, so they repeat.
    const NAMES: [&str; 6] = ["f", "get", "Inner", "\u{e9}", "имя", "名"];

    fn node(depth: usize) -> BoxedStrategy<Node> {
        let parts = if depth == 0 {
            Just(Vec::new()).boxed()
        } else {
            prop::collection::vec(node(depth - 1), 0..4).boxed()
        };
        let flags = (any::<bool>(), any::<bool>(), prop::bool::weighted(0.2));
        let overloads = prop_oneof![3 => Just(0usize), 1 => 1usize..3];
        (any::<bool>(), select(&NAMES[..]), flags, overloads, parts)
            .prop_map(
                |(class, name, (doc, deco, detached), overloads, parts)| Node {
                    class,
                    name,
                    doc,
                    deco,
                    detached,
                    overloads,
                    parts,
                },
            )
            .boxed()
    }

    /// One entity as written: its key and its 1-based lines.
    #[derive(Debug, Clone)]
    struct Def {
        kind: &'static str,
        key: String,
        first: usize,
        last: usize,
    }

    #[derive(Debug, Clone)]
    struct Page {
        ext: &'static str,
        crlf: bool,
        text: String,
        line: usize,
        defs: Vec<Def>,
        /// How often each (kind, name) was used.
        used: BTreeMap<(&'static str, String), usize>,
        /// Inside a class whose members are not listed.
        whole: usize,
        seen: BTreeSet<&'static str>,
    }

    fn page() -> impl Strategy<Value = Page> {
        (
            select(&["ts", "py", "java", "cs"][..]),
            prop::bool::weighted(0.3),
            prop::bool::weighted(0.3),
            prop::collection::vec(node(3), 1..6),
        )
            .prop_map(|(ext, crlf, open_end, nodes)| {
                let mut p = Page {
                    ext,
                    crlf,
                    text: String::new(),
                    line: 0,
                    defs: Vec::new(),
                    used: BTreeMap::new(),
                    whole: 0,
                    seen: BTreeSet::from([ext]),
                };
                for n in &nodes {
                    p.node(n, 0, "", false);
                }
                if crlf {
                    p.seen.insert("CRLF");
                }
                if open_end {
                    p.text.truncate(p.text.trim_end().len());
                }
                p
            })
    }

    impl Page {
        fn path(&self) -> String {
            format!("a.{}", self.ext)
        }

        fn put(&mut self, indent: usize, s: &str) {
            if !s.is_empty() {
                self.text.push_str(&"    ".repeat(indent));
                self.text.push_str(s);
            }
            self.text.push_str(if self.crlf { "\r\n" } else { "\n" });
            self.line += 1;
        }

        /// An entity starts on the next line. The second of a kind and name
        /// is `name#2`.
        fn begin(&mut self, kind: &'static str, name: &str) -> Option<usize> {
            if self.whole > 0 {
                return None;
            }
            let n = self.used.entry((kind, name.to_string())).or_default();
            *n += 1;
            let key = match *n {
                1 => name.to_string(),
                n => format!("{name}#{n}"),
            };
            self.defs.push(Def {
                kind,
                key,
                first: self.line + 1,
                last: 0,
            });
            Some(self.defs.len() - 1)
        }

        fn finish(&mut self, at: Option<usize>) {
            if let Some(at) = at {
                self.defs[at].last = self.line;
            }
        }

        /// `bare`: the first member of a Python class, where a comment
        /// belongs to the class.
        fn node(&mut self, n: &Node, depth: usize, owner: &str, bare: bool) {
            let top = depth == 0;
            let name = if top {
                n.name.to_string()
            } else {
                format!("{owner}.{}", n.name)
            };
            if n.detached && !bare {
                self.comment(depth, "detached");
                self.put(0, "");
                self.seen.insert("detached comment");
            }
            if !n.name.is_ascii() {
                self.seen.insert("non-ASCII name");
            }
            // Java and C# have no top-level functions.
            if n.class || (top && matches!(self.ext, "java" | "cs")) {
                self.class(n, depth, &name, bare);
            } else {
                let kind = if top { "function" } else { "member" };
                for k in 0..=n.overloads {
                    self.function(n, depth, (kind, &name), k, bare && k == 0);
                }
                if n.overloads > 0 {
                    self.seen.insert("overload");
                }
            }
        }

        fn comment(&mut self, indent: usize, s: &str) {
            let s = match self.ext {
                "py" => format!("# {s} é"),
                _ => format!("/** {s} é */"),
            };
            self.put(indent, &s);
        }

        fn lead(&mut self, n: &Node, indent: usize, doc: bool, deco: bool) {
            if n.doc && doc {
                self.comment(indent, "doc");
                self.seen.insert("doc comment");
            }
            if n.deco && deco {
                self.put(indent, if self.ext == "cs" { "[Dec]" } else { "@Dec" });
                self.seen.insert("decorator");
            }
        }

        fn function(
            &mut self,
            n: &Node,
            indent: usize,
            (kind, name): (&'static str, &str),
            k: usize,
            bare: bool,
        ) {
            let at = self.begin(kind, name);
            let ts = self.ext == "ts";
            let signature = ts && k < n.overloads;
            // TypeScript decorates only a method with a body.
            let deco = !ts || (indent > 0 && !signature);
            self.lead(n, indent, !bare, deco);
            let word = if ts && indent == 0 { "function " } else { "" };
            let id = n.name;
            match self.ext {
                "py" => {
                    self.put(indent, &format!("def {id}(a{k}):"));
                    self.put(indent + 1, "return 1");
                }
                "java" | "cs" => {
                    self.put(indent, &format!("int {id}(T{k} a) {{"));
                    self.put(indent + 1, "return 1;");
                    self.put(indent, "}");
                }
                _ if signature => self.put(indent, &format!("{word}{id}(a: T{k}): void;")),
                _ => {
                    self.put(indent, &format!("{word}{id}(a: any): void {{"));
                    self.put(indent + 1, "g();");
                    self.put(indent, "}");
                }
            }
            self.finish(at);
        }

        fn class(&mut self, n: &Node, depth: usize, name: &str, bare: bool) {
            let kind = if depth == 0 { "class" } else { "member" };
            let at = self.begin(kind, name);
            self.lead(n, depth, !bare, true);
            let id = n.name;
            let (head, close) = match self.ext {
                "py" => (format!("class {id}:"), ""),
                "ts" if depth > 0 => (format!("{id} = class {{"), "};"),
                _ => (format!("class {id} {{"), "}"),
            };
            self.put(depth, &head);
            // A nested TypeScript class is one member, and so is a Java
            // class nested twice.
            let whole = match self.ext {
                "ts" => depth >= 1,
                "java" | "cs" => depth >= 2,
                _ => false,
            };
            self.whole += usize::from(whole);
            for (i, m) in n.parts.iter().enumerate() {
                self.node(m, depth + 1, name, self.ext == "py" && i == 0);
            }
            self.whole -= usize::from(whole);
            if self.ext == "py" {
                if n.parts.is_empty() {
                    self.put(depth + 1, "pass");
                }
            } else {
                self.put(depth, close);
            }
            self.finish(at);
            if depth > 0 {
                self.seen.insert("nested class");
            }
        }

        /// The text of `def`'s lines.
        fn lines(&self, def: &Def) -> String {
            let lines: Vec<&str> = self.text.split_inclusive('\n').collect();
            lines[def.first - 1..def.last].concat()
        }

        /// Whether two classes have a member of the same name.
        fn shared_member(&self) -> bool {
            let members: BTreeSet<(&str, &str)> = self
                .defs
                .iter()
                .filter_map(|d| d.key.rsplit_once('.'))
                .map(|(owner, last)| (owner, plain(last)))
                .collect();
            let names: BTreeSet<&str> = members.iter().map(|(_, n)| *n).collect();
            names.len() < members.len()
        }

        /// Whether `def` is the first of several of its kind and name.
        fn repeated(&self, def: &Def) -> bool {
            let n = self.used.get(&(def.kind, def.key.clone()));
            n.is_some_and(|n| *n > 1)
        }

        /// The key that means only `def`.
        fn sole_key(&self, def: &Def) -> String {
            let number = if self.repeated(def) { "#1" } else { "" };
            format!("{}{number}", def.key)
        }

        /// Last parts, missing names, and names with part of their owner.
        fn queries(&self) -> BTreeSet<String> {
            let mut out: BTreeSet<String> =
                ["", "zz", "f#9", "Inner.f", "Inner.имя", "f.zz", "a::f", "é"]
                    .map(str::to_string)
                    .into();
            out.extend(self.defs.iter().map(|d| last(&d.key).to_string()));
            out
        }

        /// The entities `query` means: those with that key, else those
        /// whose last part it is, whatever their number.
        fn meant(&self, query: &str) -> Vec<&Def> {
            let find = |hit: &dyn Fn(&str) -> bool| -> Vec<&Def> {
                self.defs.iter().filter(|d| hit(&d.key)).collect()
            };
            let full = find(&|key| key == query);
            if !full.is_empty() {
                return full;
            }
            find(&|key| last(key) == query || plain(last(key)) == query)
        }
    }

    /// The part after the last dot; no generated name has one of its own.
    fn last(key: &str) -> &str {
        key.rsplit('.').next().unwrap_or(key)
    }

    /// Without the number; no generated name has a `#` of its own.
    fn plain(name: &str) -> &str {
        name.split('#').next().unwrap_or(name)
    }

    // ---- damage ----

    #[derive(Debug, Clone)]
    enum Damage {
        Cut(Index),
        Drop(Index, usize),
        Move(Index, usize, Index),
        Insert(Index, &'static str),
        Replace(String),
    }

    fn damages() -> impl Strategy<Value = Vec<Damage>> {
        let bits = &[
            "{", "}", "(", "\"", "'", "`", "#", "é", "\r", "\n", "@", "/*",
        ][..];
        let one = prop_oneof![
            3 => any::<Index>().prop_map(Damage::Cut),
            4 => (any::<Index>(), 1usize..4).prop_map(|(a, n)| Damage::Drop(a, n)),
            4 => (any::<Index>(), 1usize..5, any::<Index>())
                .prop_map(|(a, n, b)| Damage::Move(a, n, b)),
            4 => (any::<Index>(), select(bits)).prop_map(|(a, s)| Damage::Insert(a, s)),
            1 => any::<String>().prop_map(Damage::Replace),
        ];
        prop::collection::vec(one, 1..4)
    }

    fn damaged(src: &str, damages: &[Damage]) -> String {
        damages.iter().fold(src.to_string(), |src, damage| {
            let char_at = |at: &Index| {
                let ends: Vec<usize> = src.char_indices().map(|(i, _)| i).collect();
                ends.get(at.index(ends.len() + 1)).map_or(src.len(), |i| *i)
            };
            let mut lines: Vec<&str> = src.split_inclusive('\n').collect();
            let mut take = |a: &Index, n: usize| -> Vec<&str> {
                let a = a.index(lines.len() + 1);
                let b = (a + n).min(lines.len());
                lines.drain(a..b).collect()
            };
            match damage {
                Damage::Cut(a) => src[..char_at(a)].to_string(),
                Damage::Drop(a, n) => {
                    take(a, *n);
                    lines.concat()
                }
                Damage::Move(a, n, b) => {
                    let moved = take(a, *n);
                    let b = b.index(lines.len() + 1);
                    lines.splice(b..b, moved);
                    lines.concat()
                }
                Damage::Insert(a, s) => {
                    let (head, tail) = src.split_at(char_at(a));
                    format!("{head}{s}{tail}")
                }
                Damage::Replace(s) => s.clone(),
            }
        })
    }

    // ---- checks ----

    /// The span is whole lines of `src`, and they are lines `start..=end`.
    fn check_span(src: &str, r: &Resolved) -> Result<(), TestCaseError> {
        let Range { start, end } = r.range;
        prop_assert!(start <= end);
        prop_assert!(src.get(start..end).is_some(), "{:?} splits a char", r.range);
        prop_assert!(start == 0 || src[..start].ends_with('\n'), "{:?}", r);
        prop_assert!(end == src.len() || src[..end].ends_with('\n'), "{:?}", r);
        prop_assert_eq!(src[..start].matches('\n').count() + 1, r.start);
        prop_assert_eq!(src[..end].split_inclusive('\n').count(), r.end);
        Ok(())
    }

    /// `resolve` finds the one entity in `want`, or refuses and names all.
    fn check(page: &Page, query: &str, want: &[&Def]) -> Result<(), TestCaseError> {
        let (path, src) = (page.path(), page.text.as_str());
        let got = resolve(&path, src, query);
        match (want, got) {
            ([def], Ok(r)) => {
                check_span(src, &r)?;
                prop_assert_eq!(&r.name, &def.key);
                prop_assert_eq!((r.start, r.end), (def.first, def.last), "{}", def.key);
                prop_assert_eq!(&src[r.range], page.lines(def));
                let repeats: Vec<_> = page
                    .defs
                    .iter()
                    .filter(|d| d.kind == def.kind && plain(&d.key) == def.key)
                    .filter(|_| query == def.key && page.repeated(def))
                    .map(|d| (page.sole_key(d), d.first, d.last))
                    .collect();
                prop_assert_eq!(r.repeats, repeats);
            }
            ([], Err(ResolveError::Missing { closest, .. })) => {
                prop_assert!(closest.len() <= 5);
                for name in &closest {
                    prop_assert!(page.defs.iter().any(|d| d.key == *name), "{}", name);
                }
            }
            ([_, _, ..], Err(err @ ResolveError::Ambiguous { .. })) => {
                let text = err.to_string();
                let ResolveError::Ambiguous { candidates, .. } = err else {
                    unreachable!()
                };
                let all: Vec<String> = want
                    .iter()
                    .map(|d| format!("{path}::{}", page.sole_key(d)))
                    .collect();
                prop_assert!(all.iter().all(|c| text.contains(c)), "{}", text);
                prop_assert_eq!(candidates, all);
            }
            (want, got) => prop_assert!(false, "`{}`: {:?}, not {:?}", query, got, want),
        }
        Ok(())
    }

    /// Halves of a target, some with separators of their own.
    fn half() -> impl Strategy<Value = String> {
        let pool = &[
            "",
            ":",
            "::",
            "a.ts",
            "a::b.ts",
            "é/名.py",
            "C.f",
            "run.Cmd::A",
            "имя",
            ":f",
            "f:",
        ][..];
        prop_oneof![4 => select(pool).prop_map(str::to_string), 1 => any::<String>()]
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn full_name_resolves_to_its_exact_lines(page in page()) {
            for def in &page.defs {
                // A TypeScript function and class may share a key.
                let same: Vec<&Def> = page.defs.iter().filter(|d| d.key == def.key).collect();
                check(&page, &def.key, &same)?;
                let firsts: Vec<&Def> =
                    same.into_iter().filter(|d| page.repeated(d)).collect();
                check(&page, &format!("{}#1", def.key), &firsts)?;
            }
        }

        #[test]
        fn last_part_resolves_only_when_unique(page in page()) {
            for query in page.queries() {
                check(&page, &query, &page.meant(&query))?;
            }
            for def in &page.defs {
                let name = plain(last(&def.key));
                let mut firsts = page.meant(name);
                firsts.retain(|d| page.repeated(d));
                check(&page, &format!("{name}#1"), &firsts)?;
            }
        }

        #[test]
        fn split_target_rejoins(a in half(), b in half(), joined in any::<bool>()) {
            let target = if joined { format!("{a}::{b}") } else { a };
            match split_target(&target) {
                Some((path, name)) => {
                    prop_assert_eq!(format!("{path}::{name}"), target.as_str());
                    prop_assert!(!path.is_empty() && !name.is_empty());
                    prop_assert!(!path.contains("::"));
                }
                None => {
                    let at = target.find("::");
                    prop_assert!(
                        at.is_none_or(|i| i == 0 || i + 2 == target.len()),
                        "{:?} has both halves", target
                    );
                }
            }
        }

        #[test]
        fn damaged_files_never_panic(
            page in page(),
            damages in damages(),
            pick in any::<Index>(),
            garbage in any::<String>(),
        ) {
            let src = damaged(&page.text, &damages);
            let key = &pick.get(&page.defs).key;
            let firsts = [key, plain(last(key)), &garbage].map(|name| format!("{name}#1"));
            let [a, b, c] = &firsts;
            for query in [key, last(key), plain(last(key)), &garbage, "", a, b, c] {
                match resolve(&page.path(), &src, query) {
                    Ok(r) => check_span(&src, &r)?,
                    Err(err) => prop_assert!(!err.to_string().is_empty()),
                }
            }
        }
    }

    /// A path may hold `::` when it comes apart from the name.
    #[test]
    fn path_may_hold_the_separator() {
        let src = "class C {\n  f() {}\n}\n";
        let r = resolve("a::b.ts", src, "f").unwrap();
        assert_eq!((r.name.as_str(), r.start, r.end), ("C.f", 2, 2));
    }

    /// The strategies above reach every shape and outcome, so no property
    /// passes on trivial input alone.
    #[test]
    fn generator_reaches_every_outcome() {
        // What to see, and in how many of 256 cases at least.
        const WHAT: [(&str, u32); 18] = [
            ("ts", 40),
            ("py", 40),
            ("java", 40),
            ("cs", 40),
            ("nested class", 85),
            ("overload", 80),
            ("decorator", 110),
            ("doc comment", 115),
            ("detached comment", 95),
            ("non-ASCII name", 120),
            ("CRLF", 35),
            ("same member in two classes", 55),
            ("found by full name", 125),
            ("found by last part", 80),
            ("ambiguous", 60),
            ("missing", 125),
            ("damaged but parses", 40),
            ("damaged and broken", 85),
        ];
        let seen: [Cell<u32>; WHAT.len()] = Default::default();
        let config = config();
        let cases = config.cases;
        TestRunner::new(config)
            .run(&(page(), damages()), |(page, damages)| {
                let mut hit = page.seen.clone();
                if page.shared_member() {
                    hit.insert("same member in two classes");
                }
                let keys = page.defs.iter().map(|d| d.key.clone());
                for query in page.queries().into_iter().chain(keys) {
                    hit.insert(match resolve(&page.path(), &page.text, &query) {
                        Ok(r) if r.name == query => "found by full name",
                        Ok(_) => "found by last part",
                        Err(ResolveError::Ambiguous { .. }) => "ambiguous",
                        Err(ResolveError::Missing { .. }) => "missing",
                        Err(err) => return Err(TestCaseError::fail(err.to_string())),
                    });
                }
                let src = damaged(&page.text, &damages);
                hit.insert(match resolve(&page.path(), &src, "f") {
                    Err(ResolveError::Unparsed(_)) => "damaged and broken",
                    _ => "damaged but parses",
                });
                for ((what, _), seen) in WHAT.iter().zip(&seen) {
                    seen.set(seen.get() + u32::from(hit.contains(what)));
                }
                Ok(())
            })
            .unwrap();
        for ((what, least), seen) in WHAT.iter().zip(&seen) {
            println!("{what}: {} of {cases}", seen.get());
            // Scaled, as PROPTEST_CASES may ask for more.
            let least = least * cases / 256;
            assert!(seen.get() >= least, "{what}: {} of {least}", seen.get());
        }
    }
}
