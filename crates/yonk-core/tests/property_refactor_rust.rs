//! Renaming a Rust function rewrites every use and no other token of that name.
//!
//! Each file is a template: `%T` is a real use, a literal `foo` a decoy. The
//! expected result is the template rendered with the new name, so it never
//! depends on the scanner.
//!
//! Shapes a one-file scan cannot see are not generated: two globs that both
//! supply the new name, a child file reaching a module through its parent's
//! `use crate::m;`, a module re-exported with `pub use`, and names inside
//! attributes. A glob of a module that imports the target privately is
//! generated: where it can't be told from a re-export, a refusal is accepted
//! (`outsiders_of_a_private_import`), a wrong rename never.
use std::collections::BTreeMap;

use proptest::{
    prelude::*,
    sample::select,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::{
    edit::verify,
    refactor::{apply_to_file, plan, Op, Plan, RefactorError, SourceFile},
    Language,
};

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

fn rust() -> Language {
    Language::from_name("rust").unwrap()
}

const OLD: &str = "foo";
const NEW: [&str; 3] = ["zq_bar", "z9", "zq_much_longer_name"];
type Files = Vec<(String, String)>;

/// How a module reaches the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Style {
    Named,
    Group,
    Alias,
    Glob,
    Module,
    Full,
    Super,
    SuperUse,
    PubUse,
    PubGlob,
    /// Has its own `fn foo`; the target only by its full path.
    Independent,
}
use Style::*;
const STYLES: [Style; 11] = [
    Named,
    Group,
    Alias,
    Glob,
    Module,
    Full,
    Super,
    SuperUse,
    PubUse,
    PubGlob,
    Independent,
];

/// Where a module lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    File,
    NestedFile,
    /// `mod c { .. }` in a file of its own.
    Inline,
    /// `mod c { .. }` in the defining file.
    InDef,
    /// The root of a multi-file integration test.
    Integration,
}
use Place::*;
const PLACES: [Place; 5] = [File, NestedFile, Inline, InDef, Integration];

/// The defining file and its module path.
const TARGETS: [(&str, &[&str]); 4] = [
    ("k/src/lib.rs", &[]),
    ("k/src/m.rs", &["m"]),
    ("k/src/a/m.rs", &["a", "m"]),
    ("k/src/a/m/mod.rs", &["a", "m"]),
];

#[derive(Clone, Debug)]
struct Module {
    style: Style,
    place: Place,
    /// Statements using the target (see `statement`).
    uses: Vec<usize>,
    decoys: Vec<usize>,
    /// An inline `mod tests { use super::*; .. }`.
    tests: bool,
    /// A child file reaching the target through this module's import.
    kid: bool,
}

#[derive(Clone, Debug)]
struct Repo {
    target: usize,
    modules: Vec<Module>,
    def_uses: Vec<usize>,
    def_decoys: Vec<usize>,
    new: &'static str,
    crlf: bool,
    strip: bool,
}

const STATEMENTS: usize = 6;
const DECOYS: usize = 11;

fn modules() -> impl Strategy<Value = Module> {
    (
        select(STYLES.to_vec()),
        select(PLACES.to_vec()),
        prop::collection::vec(0..STATEMENTS, 1..4),
        prop::collection::vec(0..DECOYS, 0..5),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(mut style, mut place, uses, decoys, tests, kid)| {
            match (style, place) {
                // Another `fn foo` in a file that binds the target is refused.
                (Independent, InDef) => style = Full,
                // Other files can't be followed through an inline `pub use`.
                (PubUse | PubGlob, Inline | InDef | Integration) => place = File,
                // The library is not above an integration test.
                (Super | SuperUse, Integration) => place = NestedFile,
                _ => {}
            }
            Module {
                style,
                place,
                uses,
                decoys,
                tests,
                kid,
            }
        })
}

fn repos() -> impl Strategy<Value = Repo> {
    (
        0..TARGETS.len(),
        prop::collection::vec(modules(), 1..5),
        prop::collection::vec(0..STATEMENTS, 0..3),
        prop::collection::vec(0..DECOYS, 0..5),
        select(NEW.to_vec()),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(target, modules, def_uses, def_decoys, new, crlf, strip)| Repo {
                target,
                modules,
                def_uses,
                def_decoys,
                new,
                crlf,
                strip,
            },
        )
}

const STRUCT: &str = "struct S { foo: u8 }\nimpl S { fn foo(&self) {} }\n";

/// A use through `call`; `full` is the target's full path.
fn statement(kind: usize, call: &str, full: &str) -> String {
    match kind {
        0 => format!("{call}(1);"),
        1 => format!("{call}({call}(2));"),
        2 => format!("let g = {call}; g(3);"),
        3 => format!("vec![{call}(4), {full}(5)];"),
        4 => format!("println!(\"{{}} foo\", 1 + {call}::<u8>(6));"),
        _ => format!("{call}::<u8>(7); {full}(8);"),
    }
}

/// Code that names something else `foo`. `bare`: the file binds the target's
/// own name, so a local `foo` would be refused.
fn decoy(kind: usize, bare: bool) -> &'static str {
    match kind {
        0 => "// foo(1) 日本",
        1 => "let t = \"foo(1) é\";",
        2 => "s.foo();",
        3 => "let v = s.foo;",
        4 => "let v = S { foo: 1 };",
        5 => "crate::other::foo(1);",
        6 => "other::foo(1);",
        7 => "vec![s.foo, other::foo(1), crate::other::foo(2)];",
        8 => "/* foo */ let t = r\"foo\";",
        9 if !bare => "let foo = 1; let w = foo;",
        10 if !bare => "fn k(foo: u8) -> u8 { foo }",
        _ => "s.foo ();",
    }
}

fn function(uses: &[usize], decoys: &[usize], bare: bool, call: &str, full: &str) -> String {
    let mut s = String::from("pub fn run(s: &S) {\n");
    for i in 0..uses.len().max(decoys.len()) {
        if let Some(&d) = decoys.get(i) {
            s += &format!("    {}\n", decoy(d, bare));
        }
        if let Some(&u) = uses.get(i) {
            s += &format!("    {}\n", statement(u, call, full));
        }
    }
    s + "}\n"
}

impl Repo {
    /// Every file as a template, the defining file first.
    fn templates(&self) -> Files {
        let (def_path, path) = TARGETS[self.target];
        let joined = |root: &str| [&[root], path].concat().join("::");
        let mut files = BTreeMap::<String, String>::new();
        let mut add = |path: &str, text: &str| *files.entry(path.into()).or_default() += text;
        let own = joined("crate") + "::%T";

        add("k/src/lib.rs", "pub mod other;\n");
        add("k/src/other.rs", "pub fn foo(x: u8) -> u8 { x }\n");
        if let [first, rest @ ..] = path {
            add("k/src/lib.rs", &format!("pub mod {first};\n"));
            if let [second] = rest {
                add("k/src/a.rs", &format!("pub mod {second};\n"));
            }
        }
        add(
            def_path,
            &format!(
                "use crate::other as others;\n/// foo\npub fn %T<X>(x: X) -> X {{ x }}\n{STRUCT}"
            ),
        );
        // `other` is a child of lib.rs and imported elsewhere.
        if !path.is_empty() {
            add(def_path, "use crate::other;\n");
        }
        add(
            def_path,
            &function(&self.def_uses, &self.def_decoys, true, "%T", &own),
        );
        add(
            def_path,
            "mod tests {\n    use super::*;\n    fn t() { %T(1); self::%T(2); super::%T(3); }\n}\n",
        );

        for (i, m) in self.modules.iter().enumerate() {
            let c = format!("c{i}");
            let (file, module) = match m.place {
                File => (format!("k/src/{c}.rs"), vec![c.clone()]),
                NestedFile => (
                    format!("k/src/n{i}/{c}.rs"),
                    vec![format!("n{i}"), c.clone()],
                ),
                Inline => (format!("k/src/h{i}.rs"), vec![format!("h{i}"), c.clone()]),
                InDef => (
                    def_path.to_string(),
                    path.iter()
                        .map(|s| s.to_string())
                        .chain([c.clone()])
                        .collect(),
                ),
                Integration => (format!("k/tests/{c}/main.rs"), vec![]),
            };
            match m.place {
                File => add("k/src/lib.rs", &format!("pub mod {c};\n")),
                NestedFile => {
                    add("k/src/lib.rs", &format!("pub mod n{i};\n"));
                    add(&format!("k/src/n{i}.rs"), &format!("pub mod {c};\n"));
                }
                Inline => add("k/src/lib.rs", &format!("pub mod h{i};\n")),
                InDef => {}
                Integration => add(
                    &format!("k/tests/{c}/other.rs"),
                    "pub fn foo(x: u8) -> u8 { x }\n",
                ),
            }
            let root = if m.place == Integration { "k" } else { "crate" };
            let abs = joined(root);
            let full = format!("{abs}::%T");
            let up = joined(&vec!["super"; module.len()].join("::")) + "::%T";
            let (import, call) = match m.style {
                Named => (format!("use {full};\n"), "%T"),
                Group => {
                    let inner = [path, &["{%T}"]].concat().join("::");
                    (format!("use {root}::{{other as others, {inner}}};\n"), "%T")
                }
                Alias => (format!("use {full} as f;\n"), "f"),
                Glob => (format!("use {abs}::*;\n"), "%T"),
                Module if path.is_empty() => (format!("use {root} as m;\n"), "m::%T"),
                Module => (format!("use {abs};\n"), "m::%T"),
                Full | Independent => (String::new(), full.as_str()),
                Super => (String::new(), up.as_str()),
                SuperUse => (format!("use {up};\n"), "%T"),
                PubUse => (format!("pub use {full};\n"), "%T"),
                PubGlob => (format!("pub use {abs}::*;\n"), "%T"),
            };
            let bare = call == "%T" || m.place == InDef;
            let mut text = import;
            text += if m.place == Integration {
                "mod other;\n"
            } else {
                "use crate::other;\n"
            };
            text += STRUCT;
            text += &function(&m.uses, &m.decoys, bare, call, &full);
            if matches!(call, "%T" | "f") {
                text += &format!("fn own() {{ self::{call}(9); }}\n");
            }
            if m.style == Independent {
                text += "fn foo() {}\nfn own() { foo(); self::foo(); vec![foo(), self::foo()]; }\n";
            }
            if m.place != Integration {
                text += &format!("macro_rules! mac{i} {{ () => {{ ${own}(1) }} }}\n");
            }
            if m.tests {
                let call = if m.style == Super { &full } else { call };
                text += &format!("mod tests {{\n    use super::*;\n    fn t() {{ {call}(1); vec![{call}(2)]; }}\n}}\n");
            }
            if m.kid && call == "%T" && matches!(m.place, File | NestedFile) {
                text += "mod kid;\n";
                add(
                    &file.replace(".rs", "/kid.rs"),
                    "use super::*;\nfn t() { %T(1); super::%T(2); }\nmod deep { fn t() { super::super::%T(3); } }\n",
                );
                // Another file globbing the module, which may not re-export.
                let glob = module.join("::");
                add("k/src/lib.rs", &format!("mod o{i};\n"));
                add(
                    &format!("k/src/o{i}.rs"),
                    &format!("use crate::{glob}::*;\n{}", OUTSIDE[i % OUTSIDE.len()])
                        .replace("%F", &own),
                );
            }
            if matches!(m.style, PubUse | PubGlob) {
                let via = format!("crate::{}", module.join("::"));
                add("k/src/lib.rs", &format!("mod u{i};\nmod v{i};\n"));
                add(
                    &format!("k/src/u{i}.rs"),
                    &format!("use {via}::%T;\nfn t(s: S) {{ %T(1); {via}::%T(2); s.foo(); }}\n"),
                );
                add(
                    &format!("k/src/v{i}.rs"),
                    &format!("use {via}::*;\nfn t() {{ %T(1); }}\n"),
                );
            }
            if matches!(m.place, Inline | InDef) {
                text = format!("pub mod {c} {{\n{text}}}\n");
            }
            add(&file, &text);
        }
        let def = files.remove(def_path).unwrap();
        let mut out = vec![(def_path.to_string(), def)];
        out.extend(files);
        for (_, text) in &mut out {
            if self.strip {
                text.pop();
            }
            if self.crlf {
                *text = text.replace('\n', "\r\n");
            }
        }
        out
    }

    /// The same repository with module 0 in a file of its own, in `style`.
    fn with_first(mut self, style: Style) -> (Repo, String) {
        self.modules[0].style = style;
        self.modules[0].place = File;
        (self, "k/src/c0.rs".to_string())
    }
}

fn render(templates: &Files, name: &str) -> Files {
    templates
        .iter()
        .map(|(p, t)| (p.clone(), t.replace("%T", name)))
        .collect()
}

fn rename(files: &Files, from: &str, to: &str) -> Op {
    Op::Rename {
        file: files[0].0.clone(),
        symbol: from.into(),
        to: to.into(),
        via: vec![],
    }
}

fn run(files: &Files, op: &Op) -> Result<Plan, RefactorError> {
    let sources: Vec<_> = files
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    plan(&sources, op)
}

fn dump(files: &Files) -> String {
    files
        .iter()
        .map(|(p, t)| format!("--- {p}\n{t}\n"))
        .collect()
}

/// Rename in the rendered templates, and check every byte and edit count.
fn check(templates: &Files, from: &str, to: &str) -> Plan {
    let before = render(templates, from);
    let p = run(&before, &rename(&before, from, to))
        .unwrap_or_else(|e| panic!("{from} -> {to}: {e}\n{}", dump(&before)));
    let mut after = before.clone();
    for c in &p.changes {
        after.iter_mut().find(|f| f.0 == c.path).unwrap().1 = c.new_text.clone();
    }
    for (got, want) in after.iter().zip(render(templates, to)) {
        assert_eq!(got, &want, "{from} -> {to}\n{}", dump(&before));
    }
    let edits: Vec<_> = p.changes.iter().map(|c| (&c.path, c.edits)).collect();
    let want: Vec<_> = templates
        .iter()
        .map(|(p, t)| (p, t.matches("%T").count()))
        .filter(|(_, n)| *n > 0)
        .collect();
    assert_eq!(edits, want, "{}", dump(&before));
    p
}

/// Files that glob a module importing the target privately, where every use
/// can be told. `%F` is the target's full path.
const OUTSIDE: [&str; 4] = [
    "use crate::other::*;\nfn t() { crate::other::foo(1); %F(2); }\n",
    "fn t(s: S) { s.foo(); let v = s.foo; }\n",
    "use %F;\nuse crate::other::*;\nfn t() { %T(1); }\n",
    "mod t { use crate::other::*; fn t() { foo(1); self::foo(2); } }\n",
];

/// The same where the `foo`s are `other::foo`, but one file can't tell:
/// refused, never renamed.
const UNSURE: [&str; 7] = [
    "use crate::other::*;\nfn t() { foo(1); }\n",
    "use crate::other::*;\nfn t() { vec![foo(1)]; }\n",
    "use crate::other::*;\nfn t() { self::foo(1); }\n",
    "use crate::other::*;\nmod t { use super::*; fn t() { foo(1); } }\n",
    "use crate::other::*;\nmod t { fn t() { super::foo(1); } }\n",
    "mod t { use super::*; use crate::other::*; fn t() { foo(1); } }\n",
    "pub use crate::other::*;\nmod t { use super::foo; fn t() { foo(1); } }\n",
];

/// Something else named `foo` where bare `foo` is the target.
const AMBIGUOUS: [&str; 13] = [
    "fn z() { let foo = 1; }",
    "fn z(foo: u8) {}",
    "fn z() { let c = |foo| 1; }",
    "fn z(o: Option<u8>) { match o { Some(foo) => {} _ => {} } }",
    "fn z(o: Option<u8>) { if let Some(foo) = o {} }",
    "fn z() { for foo in 0..1 {} }",
    "fn z(s: S) { let S { foo } = s; }",
    "fn z(s: S) { match s { S { ref foo } => {} } }",
    "fn z() { S { foo }; }",
    "fn z() { fn foo() {} }",
    "mod z { pub fn foo() {} }",
    "fn z() { vec![|foo| 1]; }",
    "fn z() { println!(\"{foo}\", foo = 1); }",
];

proptest! {
    #![proptest_config(config())]

    #[test]
    fn rename_is_exact_and_round_trips(r in repos()) {
        let t = r.templates();
        check(&t, OLD, r.new);
        // A file with a bare decoy `foo` never binds the target bare, so the
        // old name is free wherever going back needs it.
        check(&t, r.new, OLD);
    }

    #[test]
    fn ambiguous_uses_are_refused(
        r in repos(),
        style in select(vec![Named, Group, Glob, SuperUse, PubUse, PubGlob]),
        in_def in any::<bool>(),
        snippet in select(AMBIGUOUS.to_vec()),
    ) {
        let (r, mut path) = r.with_first(style);
        let mut files = render(&r.templates(), OLD);
        if in_def {
            path.clone_from(&files[0].0);
        }
        let f = files.iter_mut().find(|f| f.0 == path).unwrap();
        f.1 += &format!("\n{snippet}\n");
        let e = run(&files, &rename(&files, OLD, r.new)).expect_err(snippet);
        prop_assert!(
            matches!(&e, RefactorError::Shadowed { file, .. } | RefactorError::CannotRewrite { file, .. } if *file == path),
            "{snippet}: {e:?}\n{}", dump(&files)
        );
    }

    #[test]
    fn colliding_new_name_is_refused(
        r in repos(),
        style in select(vec![Named, Group, Glob, SuperUse, PubUse, PubGlob]),
        in_def in any::<bool>(),
        kind in 0..5usize,
    ) {
        let (r, mut path) = r.with_first(style);
        let new = r.new;
        let mut files = render(&r.templates(), OLD);
        if in_def {
            path.clone_from(&files[0].0);
        }
        let f = files.iter_mut().find(|f| f.0 == path).unwrap();
        f.1 += &match kind {
            0 => format!("\nfn {new}() {{}}\n"),
            1 => format!("\nfn z() {{ let {new} = 1; }}\n"),
            2 => format!("\nuse crate::other::{new};\n"),
            3 => format!("\nfn z(s: T) {{ let T {{ {new} }} = s; }}\n"),
            _ => format!("\nstatic {new}: u8 = 1;\n"),
        };
        let e = run(&files, &rename(&files, OLD, new)).expect_err("a collision");
        prop_assert!(
            matches!(&e, RefactorError::Collision { file, name, .. } if *file == path && name == new),
            "{e:?}\n{}", dump(&files)
        );
    }

    #[test]
    fn outsiders_of_a_private_import(
        r in repos(),
        style in select(vec![Named, Group, Glob, SuperUse]),
        unsure in select(UNSURE.to_vec()),
        new_name in any::<bool>(),
    ) {
        let (mut r, _) = r.with_first(style);
        r.modules[0].kid = true;
        let mut t = r.templates();
        let path = "k/src/z.rs".to_string();
        if new_name {
            // Its own function of the new name is no collision.
            t.push((path, format!("use crate::c0::*;\nfn {}() {{}}\n", r.new)));
            check(&t, OLD, r.new);
        } else {
            t.push((path.clone(), format!("use crate::c0::*;\n{unsure}")));
            let files = render(&t, OLD);
            let e = run(&files, &rename(&files, OLD, r.new)).expect_err(unsure);
            prop_assert!(
                matches!(&e, RefactorError::CannotRewrite { file, .. } if *file == path),
                "{e:?}\n{}", dump(&files)
            );
        }
    }

    #[test]
    fn damaged_input_never_panics(
        r in repos(),
        file in any::<prop::sample::Index>(),
        offset in any::<prop::sample::Index>(),
        noise in ".{0,24}",
        kind in 0..4,
    ) {
        let mut files = render(&r.templates(), OLD);
        let op = rename(&files, OLD, r.new);
        let recorded = run(&files, &op).unwrap().op;
        let i = file.index(files.len());
        let (path, bad) = &mut files[i];
        let at = bad.char_indices().nth(offset.index(bad.chars().count())).unwrap().0;
        match kind {
            0 => bad.truncate(at),
            1 => bad.insert_str(at, &noise),
            2 => bad.insert_str(at, "}([{{]"),
            _ => bad.clone_from(&noise),
        }
        if let Ok(Some(text)) = apply_to_file(&recorded, path, bad) {
            prop_assert!(verify(rust(), &text).is_ok(), "{text}");
        }
        if let Ok(p) = run(&files, &op) {
            for c in p.changes {
                prop_assert!(verify(rust(), &c.new_text).is_ok(), "{}", c.new_text);
            }
        }
    }
}

#[test]
fn generator_reaches_the_scanner() {
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        failure_persistence: None,
        ..Config::default()
    });
    let mut seen = BTreeMap::<String, usize>::new();
    for _ in 0..256 {
        let r = repos().new_tree(&mut runner).unwrap().current();
        let files = render(&r.templates(), OLD);
        for (path, text) in &files {
            assert!(verify(rust(), text).is_ok(), "{path}\n{text}");
        }
        let p = run(&files, &rename(&files, OLD, r.new)).unwrap();
        let mut hit = |key: String| *seen.entry(key).or_default() += 1;
        hit(format!("target {}", r.target));
        for m in &r.modules {
            hit(format!("{:?}", m.style));
            hit(format!("{:?}", m.place));
            if m.uses.iter().any(|u| matches!(u, 3 | 4)) {
                hit("macro".into());
            }
        }
        if files.iter().any(|f| f.0.ends_with("/kid.rs")) {
            hit("kid".into());
        }
        if files
            .iter()
            .any(|f| f.0.starts_with("k/src/o") && f.0 != "k/src/other.rs")
        {
            hit("outsider".into());
        }
        if !p.op.via().is_empty() {
            hit("via".into());
        }
        if p.changes.len() >= 2 {
            hit("many files".into());
        }
    }
    let keys = (0..TARGETS.len())
        .map(|t| format!("target {t}"))
        .chain(STYLES.iter().map(|s| format!("{s:?}")))
        .chain(PLACES.iter().map(|p| format!("{p:?}")))
        .chain(["macro", "kid", "outsider", "via", "many files"].map(String::from));
    for key in keys {
        let n = seen.get(&key).copied().unwrap_or(0);
        assert!(n >= 20, "{key}: {n} of {seen:?}");
    }
}

/// What a regression case expects of renaming `foo` to `zq_bar`.
enum Want {
    /// Exactly the `%T`s, and back.
    Exact,
    Shadowed,
    Collision,
    Cannot,
}

/// A name, the templates (path, text) and the outcome.
type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], Want);

/// Shrunk cases of bugs this test found; the first file defines the target.
#[test]
fn regressions() {
    use Want::*;
    const M: (&str, &str) = ("k/src/m.rs", "pub fn %T() {}\n");
    let cases: &[Case] = &[
        (
            "a shorthand field pattern binds the name",
            &[(
                "k/src/m.rs",
                "fn %T() {}\nfn k(s: S) { let S { foo } = s; foo; }\n",
            )],
            Shadowed,
        ),
        (
            "a shorthand field pattern binds the new name",
            &[(
                "k/src/m.rs",
                "fn %T() {}\nfn k(s: S) { let S { zq_bar } = s; %T(); }\n",
            )],
            Want::Collision,
        ),
        (
            "self:: through a private import",
            &[
                M,
                ("k/src/n.rs", "use crate::m::%T;\nfn k() { self::%T(); }\n"),
            ],
            Exact,
        ),
        (
            "use super::* of a module with a private import",
            &[
                M,
                (
                    "k/src/n.rs",
                    "use crate::m::%T;\nmod t { use super::*; fn k() { %T(); } }\n",
                ),
            ],
            Exact,
        ),
        (
            "a child file through its parent's private import",
            &[
                M,
                ("k/src/n.rs", "use crate::m::%T;\nmod c;\n"),
                ("k/src/n/c.rs", "fn k() { super::%T(); }\n"),
            ],
            Exact,
        ),
        (
            "a private import in an inline module with child files",
            &[
                M,
                ("k/src/n.rs", "mod i { use crate::m::%T; mod c; }\n"),
                ("k/src/n/i/c.rs", "fn k() { super::%T(); }\n"),
            ],
            Cannot,
        ),
        (
            "an import in a function body is not the module's",
            &[
                M,
                (
                    "k/src/n.rs",
                    "mod c;\nfn k() { use crate::m::%T as f; f(); }\n",
                ),
                ("k/src/n/c.rs", "fn k() { super::foo(); }\n"),
            ],
            Exact,
        ),
        (
            "pub use in an inline module",
            &[
                M,
                (
                    "k/src/lib.rs",
                    "mod m;\npub mod api { pub use crate::m::%T; }\n",
                ),
                ("k/src/n.rs", "fn k() { crate::api::%T(); }\n"),
            ],
            Cannot,
        ),
        (
            "a module path through use super::*",
            &[
                M,
                (
                    "k/src/n.rs",
                    "use crate::m;\nmod t { use super::*; fn k() { m::%T(); } }\n",
                ),
            ],
            Exact,
        ),
        (
            "a module of another file through a glob",
            &[
                M,
                ("k/src/lib.rs", "mod m;\nmod n;\n"),
                ("k/src/n.rs", "use super::*;\nfn k() { m::%T(); }\n"),
            ],
            Exact,
        ),
        (
            "an alias through use super::*",
            &[
                M,
                (
                    "k/src/n.rs",
                    "use crate::m::%T as f;\nmod t { use super::*; fn k() { f(); } }\n",
                ),
            ],
            Exact,
        ),
        (
            "globs that name each other end",
            &[
                M,
                (
                    "k/src/n.rs",
                    "use self::t::*;\nmod t { use super::*; fn k() { x::foo(); } }\n",
                ),
            ],
            Exact,
        ),
        (
            "$crate in a macro",
            &[
                M,
                (
                    "k/src/n.rs",
                    "macro_rules! mk { () => { $crate::m::%T() } }\n",
                ),
            ],
            Exact,
        ),
        (
            "a format argument's name",
            &[(
                "k/src/m.rs",
                "fn %T() {}\nfn k() { println!(\"{foo}\", foo = 1); }\n",
            )],
            Cannot,
        ),
        (
            "a module of that name in a macro",
            &[(
                "k/src/m.rs",
                "fn %T() {}\nfn k() { vec![foo::bar(), %T::<u8>()]; }\n",
            )],
            Exact,
        ),
        (
            "a closure parameter in a macro",
            &[(
                "k/src/m.rs",
                "fn %T() {}\nfn k() { vec![|foo| foo + 1, |a, foo| 1]; }\n",
            )],
            Shadowed,
        ),
        (
            "imported as its own name",
            &[
                M,
                (
                    "k/src/n.rs",
                    "use crate::m::foo as foo;\nfn k() { foo(); }\n",
                ),
            ],
            Cannot,
        ),
        (
            "imported as the new name",
            &[
                M,
                (
                    "k/src/n.rs",
                    "use crate::m::foo as zq_bar;\nfn k() { zq_bar(); }\n",
                ),
            ],
            Want::Collision,
        ),
        (
            "a glob re-export beside the new name",
            &[
                M,
                (
                    "k/src/lib.rs",
                    "mod m;\npub use m::*;\npub fn zq_bar() {}\n",
                ),
            ],
            Want::Collision,
        ),
        (
            "a module of the same path in an integration test",
            &[
                M,
                (
                    "k/tests/t.rs",
                    "mod m;\nfn k() { m::foo(); self::m::foo(); crate::m::foo(); k::m::%T(); }\n",
                ),
            ],
            Exact,
        ),
        (
            "crate:: in an integration test that imports it",
            &[
                M,
                (
                    "k/tests/t/main.rs",
                    "use k::m::%T;\nmod c;\nfn k() { crate::%T(); }\n",
                ),
                ("k/tests/t/c.rs", "fn k() { crate::%T(); super::%T(); }\n"),
            ],
            Exact,
        ),
    ];
    let outsider = |z: &'static str| {
        [
            M,
            (
                "k/src/n.rs",
                "use crate::m::%T;\nmod tests;\npub fn q() { %T(); }\n",
            ),
            ("k/src/n/tests.rs", "use super::*;\npub fn t() { %T(); }\n"),
            ("k/src/other.rs", "pub fn foo() {}\n"),
            ("k/src/z.rs", z),
        ]
    };
    let two_globs = outsider("use crate::n::*;\nuse crate::other::*;\npub fn r() { foo(); }\n");
    let no_use = outsider("use crate::n::*;\nuse crate::other::*;\npub fn zq_bar() {}\n");
    let token = outsider("use crate::n::*;\npub fn r() { stringify!(foo); }\n");
    let chain = [
        M,
        ("k/src/n.rs", "use crate::m::%T;\nmod c;\n"),
        ("k/src/p.rs", "use crate::n::*;\nmod c;\n"),
        (
            "k/src/p/c.rs",
            "use super::*;\nuse crate::other::*;\nfn k() { foo(); }\n",
        ),
    ];
    let public = [
        M,
        ("k/src/n.rs", "pub use crate::m::%T;\n"),
        (
            "k/src/z.rs",
            "use crate::n::*;\nuse crate::m::*;\nfn k() { %T(); vec![%T]; }\n",
        ),
    ];
    let more: &[Case] = &[
        (
            "a glob of a private importer beside another",
            &two_globs,
            Cannot,
        ),
        (
            "a glob of a private importer beside the new name",
            &no_use,
            Exact,
        ),
        (
            "a macro token under a glob of a private importer",
            &token,
            Cannot,
        ),
        ("a glob of a glob of a private importer", &chain, Cannot),
        ("a glob of a re-export beside the target's", &public, Exact),
    ];
    let mut failures = Vec::new();
    for (name, files, want) in cases.iter().chain(more) {
        let templates: Files = files
            .iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect();
        let bad = templates.last().unwrap().0.clone();
        let result = std::panic::catch_unwind(|| match want {
            Exact => {
                check(&templates, OLD, NEW[0]);
            }
            _ => {
                let files = render(&templates, OLD);
                let e = run(&files, &rename(&files, OLD, NEW[0])).expect_err(name);
                let ok = match (&e, want) {
                    (RefactorError::Shadowed { file, .. }, Shadowed)
                    | (RefactorError::Collision { file, .. }, Want::Collision) => *file == bad,
                    (RefactorError::CannotRewrite { .. }, Cannot) => true,
                    _ => false,
                };
                assert!(ok, "{e:?}");
            }
        });
        if result.is_err() {
            failures.push(*name);
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// `drop` is in every module's prelude, so a glob that may not have the
/// target says nothing about it.
#[test]
fn a_prelude_function_is_not_taken_from_an_unsure_glob() {
    let files: Files = [
        ("k/src/m.rs", "pub fn drop(x: u8) {}\n"),
        ("k/src/n.rs", "use crate::m::drop;\nmod c;\n"),
        ("k/src/z.rs", "use crate::n::*;\nfn k() { drop(1); }\n"),
    ]
    .map(|(p, t)| (p.to_string(), t.to_string()))
    .to_vec();
    let e = run(&files, &rename(&files, "drop", NEW[0])).unwrap_err();
    assert!(
        matches!(&e, RefactorError::CannotRewrite { file, .. } if file == "k/src/z.rs"),
        "{e:?}"
    );
}
