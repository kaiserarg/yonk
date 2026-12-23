//! Render the repository twice so expected calls and untouched decoys are independent of the scanner.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use yonk_core::{
    edit::verify,
    merge_files,
    refactor::{plan, replay::prepare, Op, Plan, RefactorError, SigChange, SourceFile},
    Language, MergeOptions, MergeOutcome,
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

const TS: Language = Language::TypeScript;
const PY: Language = Language::Python;
const GO: Language = Language::Go;
const LANGS: [Language; 3] = [TS, PY, GO];
type Files = Vec<(String, String)>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Style {
    Def,
    Plain,
    Alias,
    Namespace,
    Independent,
}
use Style::*;

#[derive(Clone, Debug)]
struct Repo {
    files: Vec<(Style, usize)>,
    name: usize,
    crlf: bool,
    strip: bool,
    shadow: Option<(usize, usize)>,
}

fn repos() -> impl Strategy<Value = Repo> {
    (
        1..5usize,
        prop::collection::vec(
            (
                prop::sample::select(vec![Plain, Alias, Namespace, Independent]),
                1..5usize,
            ),
            1..4,
        ),
        0..3usize,
        any::<bool>(),
        any::<bool>(),
        prop::option::of((0..4usize, 0..10usize)),
    )
        .prop_map(|(count, mut files, name, crlf, strip, shadow)| {
            files.insert(0, (Def, count));
            let shadow = shadow.map(|(i, k)| (i % files.len(), k));
            Repo {
                files,
                name,
                crlf,
                strip,
                shadow,
            }
        })
}

fn names(l: Language, i: usize) -> (&'static str, &'static str) {
    if l == GO {
        ("Foo", ["ZqBar", "Z9", "ZqMuchLongerName"][i])
    } else {
        ("foo", ["zqBar", "z9", "zqMuchLongerName"][i])
    }
}
// Foreign imports of foo under another alias are excluded: ecma refuses the
// reverse rename for them.

fn binding(l: Language, k: usize) -> String {
    match l {
        TS => format!(
            "function shadow({}) {{ {} }}\n",
            if k == 0 { "foo" } else { "" },
            [
                "return foo;",
                "let foo = 1;",
                "for (const foo of []) {}",
                "function foo() {}",
                "try {} catch (foo) {}",
                "const {x: foo} = obj;",
                "const [foo] = [1];",
                "class foo {} new foo();",
                "abstract class foo {}",
                "const C = class foo {};"
            ][k]
        ),
        PY => format!(
            "def shadow({}):\n    {}\n",
            if k % 7 == 0 { "foo" } else { "" },
            [
                "return foo",
                "foo = 1",
                "for foo in []: pass",
                "def foo(): pass",
                "with ctx as foo: pass",
                "[foo for foo in []]",
                "lambda foo: foo"
            ][k % 7]
        ),
        GO => format!(
            "func shadow({}) {{ {} }}\n",
            if k % 5 == 0 { "Foo int" } else { "" },
            [
                "_ = Foo",
                "var Foo int; _ = Foo",
                "for Foo := range xs { _ = Foo }",
                "_ = func(Foo int) {}",
                "Foo := 1; _ = Foo"
            ][k % 5]
        ),
        _ => unreachable!(),
    }
}

#[derive(Default, Clone, Copy)]
struct Edits {
    // Positions 0..=4 insert a function, 5 inserts a statement.
    add: Option<usize>,
    edit: bool,
    // Only the side adding a caller imports the function.
    dormant: bool,
}

impl Repo {
    fn render(&self, l: Language, name: &str) -> Files {
        (0..self.files.len())
            .map(|i| self.file(l, i, name, Edits::default()))
            .collect()
    }
    fn file(&self, l: Language, i: usize, name: &str, e: Edits) -> (String, String) {
        let (style, count) = self.files[i];
        let old = names(l, 0).0;
        let n = if style == Independent { old } else { name };
        let stem = if i == 0 {
            "lib".into()
        } else {
            format!("app{i}")
        };
        let (path, mut s, call) = match l {
            TS => {
                let (head, call) = match style {
                    Def | Independent => (
                        format!("export function {n}(...xs: number[]) {{ return xs[0]; }}"),
                        n.into(),
                    ),
                    Plain => (format!("import {{ {n} }} from './lib';"), n.into()),
                    Alias => (format!("import {{ {n} as f }} from './lib';"), "f".into()),
                    Namespace => ("import * as lib from './lib';".into(), format!("lib.{n}")),
                };
                let text = format!(
                    r#"{head}
// foo(1) 日本
class C {{ foo() {{}} }}
const obj = new C(); obj.foo();
const data = {{ foo: 1, text: "foo(1) é" }};
"#
                );
                (format!("src/{stem}.ts"), text, call)
            }
            PY => {
                let (head, call) = match style {
                    Def | Independent => (format!("def {n}(*xs): return xs[0]"), n.into()),
                    Plain => (format!("from pkg.lib import {n}"), n.into()),
                    Alias => (format!("from .lib import {n} as f"), "f".into()),
                    Namespace => ("import pkg.lib as m".into(), format!("m.{n}")),
                };
                let text = format!(
                    r#"{head}
# foo(1) 日本
class C:
    def foo(self): pass
obj = C()
obj.foo()
g(foo=1)
data = {{"foo": 1, "text": "foo(1) é"}}
"#
                );
                (format!("pkg/{stem}.py"), text, call)
            }
            GO => {
                let pkg = if matches!(style, Def | Plain) {
                    "util".into()
                } else {
                    stem.clone()
                };
                let (head, call) = match style {
                    Def | Independent => (
                        format!("func {n}(xs ...int) int {{ return xs[0] }}"),
                        n.into(),
                    ),
                    Plain => (String::new(), n.into()),
                    Alias => ("import u \"example.com/m/util\"".into(), format!("u.{n}")),
                    Namespace => ("import \"example.com/m/util\"".into(), format!("util.{n}")),
                };
                let text = format!(
                    r#"package {pkg}
{head}
// Foo(1) 日本
var _ = "Foo(1) é"
type T{i} struct {{ Foo int }}
type C{i} struct {{}}
func (C{i}) Foo() {{}}
func decoy{i}(obj C{i}) {{ obj.Foo(); _ = T{i}{{Foo: 1}} }}
"#
                );
                (format!("{pkg}/{stem}.go"), text, call)
            }
            _ => unreachable!(),
        };
        if e.dormant && e.add.is_none() {
            let start = s.find("import ").unwrap();
            let end = start + s[start..].find('\n').unwrap() + 1;
            s.replace_range(start..end, "");
        }
        let function = |id: &str, body: &str| match l {
            TS => format!("function {id}() {{\n    {body};\n}}\n"),
            PY => format!("def {id}():\n    {body}\n"),
            _ => format!("func {id}() {{\n    {body}\n}}\n"),
        };
        for j in 0..=count {
            if e.add.map(|p| p.min(count)) == Some(j) && e.add != Some(5) {
                s += &function("fresh", &format!("{call}(999)"));
            }
            if j == count {
                break;
            }
            let x = i * 100 + j * 2 + if e.edit && j == 0 { 50 } else { 1 };
            let mut body = if e.dormant {
                x.to_string()
            } else {
                format!("{call}({x}, {call}({}))", x + 1)
            };
            if e.dormant && l == GO {
                body.insert_str(0, "_ = ")
            }
            if e.add == Some(5) && j == count - 1 {
                body += &format!("\n    {call}(999)")
            }
            s += &function(&format!("fn_{i}_{j}"), &body);
        }
        if let Some((idx, k)) = self.shadow {
            if idx == i && !matches!(style, Def | Plain) {
                s += &binding(l, k)
            }
        }
        if self.strip {
            s.pop();
        }
        if self.crlf {
            s = s.replace('\n', "\r\n")
        }
        (path, s)
    }
}

fn rename(files: &Files, a: &str, b: &str) -> Op {
    Op::Rename {
        file: files[0].0.clone(),
        symbol: a.into(),
        to: b.into(),
        via: vec![],
    }
}

fn run(files: &Files, op: &Op) -> Result<Plan, RefactorError> {
    plan(
        &files
            .iter()
            .map(|(path, text)| SourceFile { path, text })
            .collect::<Vec<_>>(),
        op,
    )
}

fn apply(l: Language, mut files: Files, a: &str, b: &str) -> Files {
    let p =
        run(&files, &rename(&files, a, b)).unwrap_or_else(|err| panic!("{l:?} {err:?} {files:?}"));
    for c in p.changes {
        verify(l, &c.new_text)
            .unwrap_or_else(|err| panic!("{l:?} {} {err:?} {}", c.path, c.new_text));
        files.iter_mut().find(|f| f.0 == c.path).unwrap().1 = c.new_text;
    }
    files
}

fn round_trip(r: &Repo, l: Language) {
    let (old, new) = names(l, r.name);
    let base = r.render(l, old);
    let after = apply(l, base.clone(), old, new);
    assert_eq!(after, r.render(l, new), "{l:?} {base:?}");
    assert_eq!(apply(l, after, new, old), base, "{l:?}");
}

fn merged(path: &str, b: &str, o: &str, t: &str) -> MergeOutcome {
    merge_files(path.as_ref(), b, o, t, &MergeOptions::default())
        .unwrap_or_else(|err| panic!("{path} {err:?} {b:?} {o:?} {t:?}"))
}

fn replay(r: &Repo, l: Language, i: usize, e: Edits) {
    let (old, new) = names(l, r.name);
    let mut files = r.render(l, old);
    let base_edits = Edits {
        dormant: e.dormant,
        ..Default::default()
    };
    files[i] = r.file(l, i, old, base_edits);
    let ops = [run(&files, &rename(&files, old, new)).unwrap().op];
    let (path, b) = &files[i];
    let o = r.file(l, i, old, Edits { edit: false, ..e }).1;
    let t = r.file(l, i, new, Edits { add: None, ..e }).1;
    let want = r.file(l, i, new, e).1;
    for (a, z, left, right) in [(&o, &t, &[][..], &ops[..]), (&t, &o, &ops[..], &[][..])] {
        let p = prepare(path, b, a, z, left, right)
            .unwrap_or_else(|| panic!("{l:?} {path} {b:?} {a:?} {z:?}"));
        match merged(path, &p.base, &p.ours, &p.theirs) {
            // Entity merge can insert LF between CRLF functions at a missing final newline.
            MergeOutcome::Clean(s) => assert_eq!(
                s.lines().collect::<Vec<_>>(),
                want.lines().collect::<Vec<_>>(),
                "{l:?} {path} {b:?} {a:?} {z:?}"
            ),
            MergeOutcome::Conflict { .. } => assert!(e.edit, "{l:?} {path} {b:?} {a:?} {z:?}"),
        }
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn rename_is_exact_and_round_trips(r in repos()) {
        for l in LANGS {
            round_trip(&r, l)
        }
    }

    #[test]
    fn shadowed_name_refuses_the_whole_plan(mut r in repos(), idx in 0..4usize, k in 0..10usize) {
        let i = idx % r.files.len();
        if i != 0 {
            r.files[i].0 = Plain;
        }
        for l in LANGS {
            let (old, new) = names(l, r.name);
            let mut files = r.render(l, old);
            let op = rename(&files, old, new);
            let (path, b) = files[i].clone();
            let t = r.render(l, new).swap_remove(i).1;
            files[i].1 += &format!("\n{}", binding(l, k));
            let err = run(&files, &op).unwrap_err();
            assert!(
                matches!(&err, RefactorError::Shadowed { file, .. } if file == &path),
                "{l:?} {err:?} {files:?}"
            );
            assert!(
                prepare(&path, &b, &files[i].1, &t, &[], &[op]).is_none(),
                "{l:?} {files:?}"
            );
        }
    }

    #[test]
    fn replay_rewrites_new_callers(mut r in repos(), idx in 0..4usize, pos in 0..6usize, edit in 0..4, dormant in any::<bool>()) {
        let i = idx % r.files.len();
        let dormant = dormant && i != 0;
        if dormant || r.files[i].0 == Independent {
            r.files[i].0 = Namespace;
        }
        for l in LANGS {
            replay(
                &r,
                l,
                i,
                Edits {
                    add: Some(pos),
                    edit: edit != 0,
                    dormant,
                },
            )
        }
    }

    #[test]
    fn both_sides_refactored_is_none(r in repos()) {
        for l in LANGS {
            let (old, new) = names(l, r.name);
            let files = r.render(l, old);
            let (path, b) = &files[0];
            let op = rename(&files, old, new);
            for other in [
                op.clone(),
                rename(&files, old, names(l, (r.name + 1) % 3).1),
                Op::Signature {
                    file: path.clone(),
                    symbol: old.into(),
                    changes: vec![SigChange::Remove {
                        index: 0,
                        name: None,
                    }],
                    via: vec![],
                },
            ] {
                for (a, z) in [(&op, &other), (&other, &op)] {
                    // Keep old references on both sides so a missing overlap guard is observable.
                    assert!(
                        prepare(
                            path,
                            b,
                            b,
                            b,
                            std::slice::from_ref(a),
                            std::slice::from_ref(z)
                        )
                        .is_none(),
                        "{l:?} {path} {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn damaged_input_never_panics(r in repos(), idx in 0..4usize, offset in any::<usize>(), noise in ".{0,24}", kind in 0..4) {
        for l in LANGS {
            let (old, new) = names(l, r.name);
            let mut files = r.render(l, old);
            let op = rename(&files, old, new);
            let i = idx % files.len();
            let (path, b) = files[i].clone();
            let o = r
                .file(
                    l,
                    i,
                    old,
                    Edits {
                        add: Some(0),
                        ..Default::default()
                    },
                )
                .1;
            let t = r.render(l, new).swap_remove(i).1;
            let bad = &mut files[i].1;
            let at = bad
                .char_indices()
                .nth(offset % bad.chars().count())
                .unwrap()
                .0;
            match kind {
                0 => bad.truncate(at),
                1 => bad.insert_str(at, &noise),
                2 => bad.insert_str(at, "}([{{]"),
                _ => bad.clone_from(&noise),
            }
            let bad = bad.clone();
            if let Ok(p) = run(&files, &op) {
                for c in p.changes {
                    verify(l, &c.new_text)
                        .unwrap_or_else(|err| panic!("{l:?} {err:?} {files:?} {c:?}"));
                }
            }
            for (a, x, y) in [(&bad, &o, &t), (&b, &bad, &t), (&b, &o, &bad)] {
                if let Some(p) = prepare(&path, a, x, y, &[], std::slice::from_ref(&op)) {
                    merged(&path, &p.base, &p.ours, &p.theirs);
                } else {
                    merged(&path, a, x, y);
                }
            }
        }
    }
}

#[test]

fn direct_and_qualified_callers() {
    for l in LANGS {
        let r = Repo {
            files: vec![(Def, 1), (Plain, 1), (Namespace, 2), (Alias, 1)],
            name: 0,
            crlf: false,
            strip: false,
            shadow: Some((3, 1)),
        };
        round_trip(&r, l);
        for i in 0..4 {
            replay(
                &r,
                l,
                i,
                Edits {
                    add: Some(1),
                    ..Default::default()
                },
            );
        }
    }
}
