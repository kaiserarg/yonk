//! End-to-end tests of the TS/JS scanner through `plan` and
//! `apply_to_file`.

use crate::refactor::replay::{prepare_in, SideManifests};
use crate::refactor::{
    apply_to_file, apply_to_file_in, plan, Manifests, Op, RefactorError, SigChange, SourceFile,
};

fn rename(file: &str, symbol: &str, to: &str) -> Op {
    Op::Rename {
        file: file.into(),
        symbol: symbol.into(),
        to: to.into(),
        via: Vec::new(),
    }
}

fn sig(file: &str, symbol: &str, changes: Vec<SigChange>) -> Op {
    Op::Signature {
        file: file.into(),
        symbol: symbol.into(),
        changes,
        via: Vec::new(),
    }
}

fn add(index: usize, param: &str, arg: &str) -> SigChange {
    SigChange::Add {
        index,
        param: param.into(),
        arg: arg.into(),
    }
}

fn rm(index: usize) -> SigChange {
    SigChange::Remove { index, name: None }
}

/// (description, files as (path, text), operation, expected outcome).
type Case = (&'static str, Vec<(&'static str, &'static str)>, Op, Want);

/// What a plan should do.
enum Want {
    /// These files (path, new text) change; every other file is untouched.
    Ok(&'static [(&'static str, &'static str)]),
    Shadowed(&'static str, usize),
    Collision(&'static str, usize),
    CannotRewrite(&'static str, usize),
    NoDefinition,
}

fn check(name: &str, files: &[(&str, &str)], op: &Op, want: &Want) {
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    let got = plan(&sources, op);
    match (want, got) {
        (Want::Ok(expected), Ok(p)) => {
            let changed: Vec<(&str, &str)> = p
                .changes
                .iter()
                .map(|c| (c.path.as_str(), c.new_text.as_str()))
                .collect();
            assert_eq!(&changed, expected, "{name}");
            // Replay agrees with the plan, file by file.
            for (path, text) in files {
                let replayed = apply_to_file(op, path, text).unwrap();
                let planned = expected.iter().find(|(p, _)| p == path).map(|(_, t)| *t);
                assert_eq!(replayed.as_deref(), planned, "{name}: replay of {path}");
            }
        }
        (Want::Shadowed(f, l), Err(RefactorError::Shadowed { file, line })) => {
            assert_eq!((file.as_str(), line), (*f, *l), "{name}")
        }
        (Want::Collision(f, l), Err(RefactorError::Collision { file, line, .. })) => {
            assert_eq!((file.as_str(), line), (*f, *l), "{name}")
        }
        (Want::CannotRewrite(f, l), Err(RefactorError::CannotRewrite { file, line, .. })) => {
            assert_eq!((file.as_str(), line), (*f, *l), "{name}")
        }
        (Want::NoDefinition, Err(RefactorError::NoDefinition { .. })) => {}
        (_, got) => panic!("{name}: unexpected {got:?}"),
    }
}

const LIB: &str = "export function foo(a: number, b: string): number {\n  return a;\n}\n\nexport function other() {\n  return foo(1, 'x');\n}\n";

#[test]
fn renames() {
    let cases: Vec<Case> = vec![
        (
            "definition, direct import, alias, namespace, re-export, untouched non-importer",
            vec![
                ("src/lib.ts", LIB),
                (
                    "src/app.ts",
                    "import { foo, other } from './lib';\nconst o = { foo: 1 };\nexport const x = foo(2, 'y') + o.foo;\n",
                ),
                (
                    "src/alias.ts",
                    "import { foo as f } from \"./lib.js\";\nf(1, 'a');\n",
                ),
                (
                    "src/ns.ts",
                    "import * as lib from '../src/lib';\nlib.foo(3, 'z');\nlet t: typeof lib.foo;\nlet u: lib.T;\nlib.other();\n",
                ),
                ("src/index.ts", "export { foo, other } from './lib';\nexport { foo as legacy } from './lib';\n"),
                ("src/unrelated.ts", "function foo() {}\nfoo();\n"),
                ("src/elsewhere.ts", "import { foo } from './other';\nfoo();\n"),
            ],
            rename("src/lib.ts", "foo", "bar"),
            Want::Ok(&[
                (
                    "src/lib.ts",
                    "export function bar(a: number, b: string): number {\n  return a;\n}\n\nexport function other() {\n  return bar(1, 'x');\n}\n",
                ),
                (
                    "src/app.ts",
                    "import { bar, other } from './lib';\nconst o = { foo: 1 };\nexport const x = bar(2, 'y') + o.foo;\n",
                ),
                ("src/alias.ts", "import { bar as f } from \"./lib.js\";\nf(1, 'a');\n"),
                (
                    "src/ns.ts",
                    "import * as lib from '../src/lib';\nlib.bar(3, 'z');\nlet t: typeof lib.bar;\nlet u: lib.T;\nlib.other();\n",
                ),
                ("src/index.ts", "export { bar, other } from './lib';\nexport { bar as legacy } from './lib';\n"),
            ]),
        ),
        (
            "index file, arrow definition, tsx component use",
            vec![
                ("ui/lib/index.tsx", "export const Foo = (props: P) => <div>{props.x}</div>;\nexport { Foo as Default };\n"),
                ("ui/app.tsx", "import { Foo } from './lib';\nexport const App = () => <Foo x={1}><foo /></Foo>;\n"),
            ],
            rename("ui/lib/index.tsx", "Foo", "Bar"),
            Want::Ok(&[
                ("ui/lib/index.tsx", "export const Bar = (props: P) => <div>{props.x}</div>;\nexport { Bar as Default };\n"),
                ("ui/app.tsx", "import { Bar } from './lib';\nexport const App = () => <Bar x={1}><foo /></Bar>;\n"),
            ]),
        ),
        (
            "javascript: CommonJS exports and requires",
            vec![
                ("lib.js", "function foo(a) { return a; }\nmodule.exports = { foo };\nexports.foo = foo;\n"),
                ("a.js", "const { foo } = require('./lib');\nfoo(1);\n"),
                ("b.js", "const { foo: g } = require('./lib.js');\ng(2);\nrequire('./lib').foo(3);\n"),
                ("c.mjs", "import { foo } from './lib.js';\nexport default function main() { return foo(4); }\n"),
            ],
            rename("lib.js", "foo", "bar"),
            Want::Ok(&[
                ("lib.js", "function bar(a) { return a; }\nmodule.exports = { bar };\nexports.bar = bar;\n"),
                ("a.js", "const { bar } = require('./lib');\nbar(1);\n"),
                ("b.js", "const { bar: g } = require('./lib.js');\ng(2);\nrequire('./lib').bar(3);\n"),
                ("c.mjs", "import { bar } from './lib.js';\nexport default function main() { return bar(4); }\n"),
            ]),
        ),
        (
            "local export clause and default export",
            vec![(
                "m.ts",
                "const foo = function (x: number) { return x; };\nexport { foo };\nexport default foo;\n",
            )],
            rename("m.ts", "foo", "bar"),
            Want::Ok(&[(
                "m.ts",
                "const bar = function (x: number) { return x; };\nexport { bar };\nexport default bar;\n",
            )]),
        ),
        (
            "parameter shadows the name in an importer",
            vec![
                ("src/lib.ts", LIB),
                ("src/app.ts", "import { foo } from './lib';\nfoo(1, '');\nfunction g(foo: number) {\n  return foo;\n}\n"),
            ],
            rename("src/lib.ts", "foo", "bar"),
            Want::Shadowed("src/app.ts", 3),
        ),
        (
            "local variable shadows in the defining file",
            vec![("src/lib.ts", "export function foo() {}\nfunction g() {\n  const foo = 1;\n  return foo;\n}\n")],
            rename("src/lib.ts", "foo", "bar"),
            Want::Shadowed("src/lib.ts", 3),
        ),
        (
            "catch parameter shadows the alias",
            vec![
                ("src/lib.ts", LIB),
                ("src/app.ts", "import { foo as f } from './lib';\ntry { f(1, ''); } catch (f) {}\n"),
            ],
            rename("src/lib.ts", "foo", "bar"),
            Want::Shadowed("src/app.ts", 2),
        ),
        (
            "new name already defined in the defining file",
            vec![("src/lib.ts", LIB), ("src/x.ts", "export const bar = 1;\n")],
            rename("src/lib.ts", "other", "foo"),
            Want::Collision("src/lib.ts", 1),
        ),
        (
            "new name already imported by an importer",
            vec![
                ("src/lib.ts", LIB),
                ("src/app.ts", "import { bar } from './x';\nimport { foo } from './lib';\nfoo(bar, '');\n"),
            ],
            rename("src/lib.ts", "foo", "bar"),
            Want::Collision("src/app.ts", 1),
        ),
        (
            "new name in a file that does not import the target is fine",
            vec![("src/lib.ts", LIB), ("src/x.ts", "export const bar = foo;\n")],
            rename("src/lib.ts", "foo", "bar"),
            Want::Ok(&[(
                "src/lib.ts",
                "export function bar(a: number, b: string): number {\n  return a;\n}\n\nexport function other() {\n  return bar(1, 'x');\n}\n",
            )]),
        ),
        (
            "shorthand object property is refused",
            vec![
                ("src/lib.ts", LIB),
                ("src/app.ts", "import { foo } from './lib';\nexport const api = { foo };\n"),
            ],
            rename("src/lib.ts", "foo", "bar"),
            Want::CannotRewrite("src/app.ts", 2),
        ),
        (
            "export * as namespace re-export is refused",
            vec![("src/lib.ts", LIB), ("src/index.ts", "export * as lib from './lib';\n")],
            rename("src/lib.ts", "foo", "bar"),
            Want::CannotRewrite("src/index.ts", 1),
        ),
        (
            "namespace passed as a value is refused",
            vec![
                ("src/lib.ts", LIB),
                ("src/app.ts", "import * as lib from './lib';\nuse(lib);\n"),
            ],
            rename("src/lib.ts", "foo", "bar"),
            Want::CannotRewrite("src/app.ts", 2),
        ),
        (
            "export default function definition; default import untouched",
            vec![
                ("d.ts", "export default function foo(a: number) {\n  return foo(a - 1);\n}\n"),
                ("e.ts", "import foo from './d';\nfoo(1);\n"),
            ],
            rename("d.ts", "foo", "bar"),
            Want::Ok(&[(
                "d.ts",
                "export default function bar(a: number) {\n  return bar(a - 1);\n}\n",
            )]),
        ),
        (
            "two definitions",
            vec![("a.js", "function foo() {}\nfunction foo() {}\n")],
            rename("a.js", "foo", "bar"),
            Want::NoDefinition,
        ),
        (
            "no definition",
            vec![("a.ts", "const foo = 1;\n")],
            rename("a.ts", "foo", "bar"),
            Want::NoDefinition,
        ),
        (
            "nested function is not a top-level definition",
            vec![("a.ts", "function outer() {\n  function foo() {}\n}\n")],
            rename("a.ts", "foo", "bar"),
            Want::NoDefinition,
        ),
        (
            "overloads are refused",
            vec![("a.ts", "export function foo(a: string): void;\nexport function foo(a: any) {}\n")],
            rename("a.ts", "foo", "bar"),
            Want::CannotRewrite("a.ts", 1),
        ),
    ];
    for (name, files, op, want) in &cases {
        check(name, files, op, want);
    }
}

/// A name of another module's export is not a local name; it collides only
/// where this file would then export the new name twice.
#[test]
fn foreign_names_are_not_collisions() {
    let cases: Vec<Case> = vec![
("aliased foreign import", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "import { foo } from './lib';\nimport { bar as b } from './other';\nfoo();\n")], rename("src/lib.ts", "foo", "bar"), Want::Ok(&[("src/lib.ts", "export function bar() {}\n"), ("src/app.ts", "import { bar } from './lib';\nimport { bar as b } from './other';\nbar();\n")])),
("aliased foreign type import", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "import { foo } from './lib';\nimport { type bar as b } from './other';\nfoo();\n")], rename("src/lib.ts", "foo", "bar"), Want::Ok(&[("src/lib.ts", "export function bar() {}\n"), ("src/app.ts", "import { bar } from './lib';\nimport { type bar as b } from './other';\nbar();\n")])),
("the reverse rename beside an aliased foreign import", vec![("src/lib.ts", "export function bar() {}\n"), ("src/app.ts", "import { bar } from './lib';\nimport { foo as x } from './other';\nbar();\n")], rename("src/lib.ts", "bar", "foo"), Want::Ok(&[("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "import { foo } from './lib';\nimport { foo as x } from './other';\nfoo();\n")])),
("aliased foreign import and re-export in the defining file", vec![("src/lib.ts", "export function foo() {}\nimport { bar as b } from './other';\nexport { bar as c } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Ok(&[("src/lib.ts", "export function bar() {}\nimport { bar as b } from './other';\nexport { bar as c } from './other';\n")])),
("aliased foreign re-export in a barrel", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "export { foo } from './lib';\nexport { bar as b } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Ok(&[("src/lib.ts", "export function bar() {}\n"), ("src/app.ts", "export { bar } from './lib';\nexport { bar as b } from './other';\n")])),
("foreign re-export in an importer that does not re-export the function", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "import { foo } from './lib';\nexport { bar } from './other';\nfoo();\n")], rename("src/lib.ts", "foo", "bar"), Want::Ok(&[("src/lib.ts", "export function bar() {}\n"), ("src/app.ts", "import { bar } from './lib';\nexport { bar } from './other';\nbar();\n")])),
("foreign re-export under the new name in an importer that does not re-export the function", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "import { foo } from './lib';\nexport { y as bar } from './other';\nfoo();\n")], rename("src/lib.ts", "foo", "bar"), Want::Ok(&[("src/lib.ts", "export function bar() {}\n"), ("src/app.ts", "import { bar } from './lib';\nexport { y as bar } from './other';\nbar();\n")])),
("foreign import binds the new name", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "import { foo } from './lib';\nimport { bar } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/app.ts", 2)),
("foreign import under the new name binds the new name", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "import { foo } from './lib';\nimport { y as bar } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/app.ts", 2)),
("foreign import aliased to itself binds the new name", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "import { foo } from './lib';\nimport { bar as bar } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/app.ts", 2)),
("foreign re-export in the defining file", vec![("src/lib.ts", "export function foo() {}\nexport { bar } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/lib.ts", 2)),
("foreign re-export under the new name in the defining file", vec![("src/lib.ts", "export function foo() {}\nexport { y as bar } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/lib.ts", 2)),
("foreign re-export with a string alias in the defining file", vec![("src/lib.ts", "export function foo() {}\nexport { bar as \"bar\" } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/lib.ts", 2)),
("foreign namespace export in the defining file", vec![("src/lib.ts", "export function foo() {}\nexport * as bar from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/lib.ts", 2)),
("local export under the new name in the defining file", vec![("src/lib.ts", "export function foo() {}\nimport { y } from './other';\nexport { y as bar };\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/lib.ts", 3)),
("named barrel that already exports the new name", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "export { foo } from './lib';\nexport { y as bar } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/app.ts", 2)),
("star barrel that already exports the new name", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "export * from './lib';\nexport { y as bar } from './other';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/app.ts", 2)),
("foreign re-export before the local re-export of the function", vec![("src/lib.ts", "export function foo() {}\n"), ("src/app.ts", "export { bar } from './other';\nimport { foo } from './lib';\nexport { foo };\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/app.ts", 1)),
("aliased import of the new name from the defining module", vec![("src/lib.ts", "export function foo() {}\nexport interface bar {}\n"), ("src/app.ts", "import { foo, bar as b } from './lib';\n")], rename("src/lib.ts", "foo", "bar"), Want::Collision("src/app.ts", 1)),
    ];
    for (name, files, op, want) in &cases {
        check(name, files, op, want);
    }
}

#[test]
fn class_names_are_value_bindings() {
    let cases: Vec<Case> = vec![
        (
            "inner class shadows the import",
            vec![("src/lib.ts", LIB), ("src/app.ts", "import { foo } from './lib';\nfoo(1, '');\nfunction g() {\n  class foo {}\n  return new foo();\n}\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Shadowed("src/app.ts", 4),
        ),
        (
            "inner class shadows the import, tsx",
            vec![("src/lib.ts", LIB), ("src/app.tsx", "import { foo } from './lib';\nfoo(1, '');\nfunction g() {\n  class foo {}\n  return new foo();\n}\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Shadowed("src/app.tsx", 4),
        ),
        (
            "abstract class shadows the import",
            vec![("src/lib.ts", LIB), ("src/app.ts", "import { foo } from './lib';\nfoo(1, '');\nfunction g() {\n  abstract class foo {}\n}\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Shadowed("src/app.ts", 4),
        ),
        (
            "named class expression shadows the import",
            vec![("src/lib.ts", LIB), ("src/app.ts", "import { foo } from './lib';\nfoo(1, '');\nfunction g() {\n  const C = class foo {};\n}\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Shadowed("src/app.ts", 4),
        ),
        (
            "class shadows the alias",
            vec![("src/lib.ts", LIB), ("src/app.ts", "import { foo as f } from './lib';\nfunction g() { class f {} return new f(); }\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Shadowed("src/app.ts", 2),
        ),
        (
            "class shadows the namespace",
            vec![("src/lib.ts", LIB), ("src/app.ts", "import * as lib from './lib';\nfunction g() { class lib {} return new lib(); }\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Shadowed("src/app.ts", 2),
        ),
        (
            "new name is a class of the defining file",
            vec![("src/lib.ts", "export function foo() {}\nclass Bar {}\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Collision("src/lib.ts", 2),
        ),
        (
            "new name is a class of an importer",
            vec![("src/lib.ts", LIB), ("src/app.ts", "import { foo } from './lib';\nclass Bar {}\nfoo(1, '');\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Collision("src/app.ts", 2),
        ),
        (
            "interface of the same name is a type",
            vec![("src/lib.ts", "export function foo() {}\ninterface foo {}\nlet x: foo;\nfoo();\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Ok(&[("src/lib.ts", "export function Bar() {}\ninterface foo {}\nlet x: foo;\nBar();\n")]),
        ),
        (
            "type alias of the same name is a type",
            vec![("src/lib.ts", "export function foo() {}\ntype foo = string;\nlet x: foo;\nfoo();\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Ok(&[("src/lib.ts", "export function Bar() {}\ntype foo = string;\nlet x: foo;\nBar();\n")]),
        ),
        (
            "type parameter of the same name is a type",
            vec![("src/lib.ts", "export function foo() {}\nfunction id<foo>(x: foo) { return x; }\nfoo();\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Ok(&[("src/lib.ts", "export function Bar() {}\nfunction id<foo>(x: foo) { return x; }\nBar();\n")]),
        ),
        (
            "interface with the new name is no collision",
            vec![("src/lib.ts", "export function foo() {}\ninterface Bar {}\nfoo();\n")],
            rename("src/lib.ts", "foo", "Bar"),
            Want::Ok(&[("src/lib.ts", "export function Bar() {}\ninterface Bar {}\nBar();\n")]),
        ),
    ];
    for (name, files, op, want) in &cases {
        check(name, files, op, want);
    }
}

#[test]
fn signatures() {
    let cases: Vec<Case> = vec![
        (
            "add a parameter: definition and calls through every binding",
            vec![
                ("src/lib.ts", LIB),
                ("src/app.ts", "import { foo as f } from './lib';\nimport * as lib from './lib';\nf(1, 'a');\nlib.foo(2, 'b');\nlet t: typeof f;\n"),
                ("src/unrelated.ts", "function foo(a, b) {}\nfoo(1, 2);\n"),
            ],
            sig("src/lib.ts", "foo", vec![add(0, "ctx: Ctx", "ctx")]),
            Want::Ok(&[
                (
                    "src/lib.ts",
                    "export function foo(ctx: Ctx, a: number, b: string): number {\n  return a;\n}\n\nexport function other() {\n  return foo(ctx, 1, 'x');\n}\n",
                ),
                (
                    "src/app.ts",
                    "import { foo as f } from './lib';\nimport * as lib from './lib';\nf(ctx, 1, 'a');\nlib.foo(ctx, 2, 'b');\nlet t: typeof f;\n",
                ),
            ]),
        ),
        (
            "remove and move, JavaScript with default and rest-free params",
            vec![
                ("lib.js", "export const foo = (a, b = 2, c) => a + b + c;\n"),
                ("app.jsx", "import { foo } from './lib';\nexport const v = foo(1, 2, 3);\nexport const w = <div>{foo(4, 5, 6)}</div>;\n"),
            ],
            sig("lib.js", "foo", vec![rm(0), SigChange::Move { from: 0, to: 1 }]),
            Want::Ok(&[
                ("lib.js", "export const foo = (c, b = 2) => a + b + c;\n"),
                ("app.jsx", "import { foo } from './lib';\nexport const v = foo(3, 2);\nexport const w = <div>{foo(6, 5)}</div>;\n"),
            ]),
        ),
        (
            "function passed as a value is refused",
            vec![
                ("src/lib.ts", LIB),
                ("src/app.ts", "import { foo } from './lib';\n[1].map(foo);\n"),
            ],
            sig("src/lib.ts", "foo", vec![rm(1)]),
            Want::CannotRewrite("src/app.ts", 2),
        ),
        (
            "spread argument is refused",
            vec![
                ("src/lib.ts", LIB),
                ("src/app.ts", "import { foo } from './lib';\nfoo(...args);\n"),
            ],
            sig("src/lib.ts", "foo", vec![rm(1)]),
            Want::CannotRewrite("src/app.ts", 2),
        ),
        (
            "re-export under another name is refused",
            vec![("src/lib.ts", LIB), ("src/index.ts", "export { foo as legacy } from './lib';\n")],
            sig("src/lib.ts", "foo", vec![rm(1)]),
            Want::CannotRewrite("src/index.ts", 1),
        ),
        (
            "default import of the defining module is refused",
            vec![("src/lib.ts", LIB), ("src/app.ts", "import lib from './lib';\nlib();\n")],
            sig("src/lib.ts", "foo", vec![rm(1)]),
            Want::CannotRewrite("src/app.ts", 1),
        ),
        (
            "bare arrow parameter is refused",
            vec![("a.ts", "export const foo = x => x;\n")],
            sig("a.ts", "foo", vec![add(1, "y", "0")]),
            Want::CannotRewrite("a.ts", 1),
        ),
        (
            "this parameter is refused",
            vec![("a.ts", "export function foo(this: Window, a: number) {}\n")],
            sig("a.ts", "foo", vec![rm(0)]),
            Want::CannotRewrite("a.ts", 1),
        ),
        (
            "shadowing parameter refuses the signature change too",
            vec![("a.ts", "export function foo(a: number) {}\nconst g = (foo: any) => foo(1);\n")],
            sig("a.ts", "foo", vec![rm(0)]),
            Want::Shadowed("a.ts", 2),
        ),
    ];
    for (name, files, op, want) in &cases {
        check(name, files, op, want);
    }
}

#[test]
fn resolves_specifiers() {
    let cases = [
        ("src/app.ts", "./lib", "src/lib.ts", true),
        ("src/app.ts", "./lib.js", "src/lib.ts", true),
        ("src/app.ts", "./lib.js", "src/lib.tsx", true),
        ("src/app.ts", "./lib", "src/lib/index.ts", true),
        ("src/lib/x.ts", ".", "src/lib/index.ts", true),
        ("src/a/app.ts", "../lib", "src/lib.ts", true),
        ("src/app.ts", "./lib", "src/library.ts", false),
        ("src/app.ts", "lib", "lib.ts", false),
        ("src/app.ts", "@/lib", "src/lib.ts", false),
        ("app.ts", "../lib", "lib.ts", false),
        ("src/app.ts", "./lib.json", "src/lib.ts", false),
    ];
    for (importer, spec, def, want) in cases {
        assert_eq!(
            super::resolves(importer, spec, def),
            want,
            "{importer} {spec} {def}"
        );
    }
}

#[test]
fn non_importer_is_out_of_scope() {
    let op = rename("src/lib.ts", "foo", "bar");
    // Same name, no import of the defining module: untouched, even with a
    // shadowing parameter that would refuse an importer.
    let src = "import { foo } from './other';\nfunction g(foo) { return foo; }\n";
    assert_eq!(apply_to_file(&op, "src/app.ts", src), Ok(None));
    // The defining file no longer defines it: nothing to replay.
    assert_eq!(apply_to_file(&op, "src/lib.ts", "export {};\n"), Ok(None));
}

/// The files a rename of `foo` to `bar` in `def` changes, in plan order.
/// Replay with the same file list must agree with the plan on every file.
fn renamed_in(files: &[(&str, &str)], def: &str) -> Vec<String> {
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    // The planned operation also records the barrels it went through.
    let p = plan(&sources, &rename(def, "foo", "bar")).unwrap();
    let manifests = Manifests::from_files(&sources);
    for (path, text) in files {
        let replayed = apply_to_file_in(&p.op, path, text, &manifests).unwrap();
        let planned = p.changes.iter().find(|c| c.path == *path);
        assert_eq!(
            replayed.as_deref(),
            planned.map(|c| c.new_text.as_str()),
            "{def}: replay of {path}"
        );
    }
    p.changes.iter().map(|c| c.path.clone()).collect()
}

const FOO: &str = "export function foo() {}\n";

fn imports_foo(spec: &str) -> String {
    format!("import {{ foo }} from '{spec}';\nfoo();\n")
}

/// `src/lib.ts` and `src/lib/index.ts` both exist: an importer follows the
/// one its specifier means, and only that one.
#[test]
fn file_and_index_of_the_same_name() {
    const PATHS: &str = r#"{"compilerOptions": {"paths": {"@/*": ["./src/*"]}}}"#;
    const BASE: &str = r#"{"compilerOptions": {"baseUrl": "."}}"#;
    // (importer, specifier, tsconfig, whether it means the index)
    let mut cases = vec![
        ("src/app.ts", "@/lib", Some(PATHS), false),
        ("src/app.ts", "@/lib.js", Some(PATHS), false),
        ("src/app.ts", "@/lib/", Some(PATHS), true),
        ("src/app.ts", "@/lib/index", Some(PATHS), true),
        ("src/app.ts", "src/lib", Some(BASE), false),
        ("src/app.ts", "src/lib/", Some(BASE), true),
    ];
    for config in [None, Some(PATHS)] {
        cases.extend([
            ("src/app.ts", "./lib", config, false),
            ("src/app.ts", "./lib.js", config, false),
            ("src/app.ts", "./lib/index", config, true),
            ("src/app.ts", "./lib/index.js", config, true),
            ("src/app.ts", "./lib/", config, true),
            ("src/lib/x.ts", ".", config, true),
            ("src/lib/x.ts", "../lib", config, false),
            ("src/lib/sub/x.ts", "..", config, true),
        ]);
    }
    for (importer, spec, config, index) in cases {
        let text = imports_foo(spec);
        let mut files = vec![
            ("src/lib.ts", FOO),
            ("src/lib/index.ts", FOO),
            (importer, text.as_str()),
        ];
        files.extend(config.map(|c| ("tsconfig.json", c)));
        for (def, follows) in [("src/lib.ts", !index), ("src/lib/index.ts", index)] {
            let mut want = vec![def];
            want.extend(follows.then_some(importer));
            assert_eq!(
                renamed_in(&files, def),
                want,
                "{spec} in {importer}, renaming in {def}, tsconfig {config:?}"
            );
        }
    }
}

/// `src/lib.ts` re-exports from its own `src/lib/index.ts`.
#[test]
fn file_is_a_barrel_of_the_index_of_the_same_name() {
    let app = imports_foo("./lib");
    let files = [
        ("src/lib/index.ts", FOO),
        ("src/lib.ts", "export { foo } from './lib/index';\n"),
        ("src/app.ts", app.as_str()),
    ];
    let mut got = renamed_in(&files, "src/lib/index.ts");
    got.sort();
    assert_eq!(got, ["src/app.ts", "src/lib.ts", "src/lib/index.ts"]);
}

/// With one of the two files, or a pair whose winner isn't known, `./lib`
/// follows whichever file defines the symbol.
#[test]
fn file_or_index_without_a_known_winner() {
    // (files defining `foo`, specifier, those the importer follows)
    let cases: &[(&[&str], &str, &[&str])] = &[
        (&["src/lib.ts"], "./lib", &["src/lib.ts"]),
        (&["src/lib.ts"], "./lib/", &["src/lib.ts"]),
        (&["src/lib/index.ts"], "./lib", &["src/lib/index.ts"]),
        (&["src/lib/index.ts"], "./lib/", &["src/lib/index.ts"]),
        // Which is first depends on tsc's `moduleResolution`.
        (
            &["src/lib.js", "src/lib/index.ts"],
            "./lib",
            &["src/lib.js", "src/lib/index.ts"],
        ),
        // `./lib` never names `lib.mts`.
        (
            &["src/lib.mts", "src/lib/index.ts"],
            "./lib",
            &["src/lib.mts", "src/lib/index.ts"],
        ),
        (
            &["src/lib.js", "src/lib/index.js"],
            "./lib",
            &["src/lib.js"],
        ),
    ];
    for (defs, spec, follows) in cases {
        let text = imports_foo(spec);
        let mut files: Vec<(&str, &str)> = defs.iter().map(|d| (*d, FOO)).collect();
        files.push(("src/app.ts", &text));
        for def in *defs {
            let mut want = vec![*def];
            want.extend(follows.contains(def).then_some("src/app.ts"));
            assert_eq!(renamed_in(&files, def), want, "{spec} of {defs:?}: {def}");
        }
    }
    // Without the file list, either definition matches.
    for def in ["src/lib.ts", "src/lib/index.ts"] {
        assert_eq!(
            apply_to_file(
                &rename(def, "foo", "bar"),
                "src/app.ts",
                &imports_foo("./lib")
            ),
            Ok(Some("import { bar } from './lib';\nbar();\n".into())),
            "{def}"
        );
    }
}

/// Theirs renames the index's `foo` while ours adds a caller: only a caller
/// of the index is rewritten.
#[test]
fn replay_tells_the_file_from_the_index() {
    let tree = Manifests::from_files(&[
        SourceFile {
            path: "src/lib.ts",
            text: "",
        },
        SourceFile {
            path: "src/lib/index.ts",
            text: "",
        },
    ]);
    let sides = SideManifests {
        base: tree.clone(),
        ours: tree.clone(),
        theirs: tree,
    };
    let op = rename("src/lib/index.ts", "foo", "bar");
    let base = "export const x = 1;\n";
    for (spec, want) in [
        ("./lib", None),
        (
            "./lib/index",
            Some("import { bar } from './lib/index';\nbar();\n"),
        ),
    ] {
        let ours = imports_foo(spec);
        let ops = std::slice::from_ref(&op);
        let p = prepare_in("src/app.ts", base, &ours, base, &[], ops, &sides);
        assert_eq!(p.as_ref().map(|p| p.ours.as_str()), want, "{spec}");
    }
}
