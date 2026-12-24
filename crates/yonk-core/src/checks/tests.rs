use super::*;

/// One merge of one file and the finding it must (or must not) produce.
struct Case {
    name: &'static str,
    base: &'static str,
    ours: &'static str,
    theirs: &'static str,
    merged: &'static str,
    kind: FindingKind,
    /// `Some(symbol)`: a finding of `kind` for `symbol` is expected.
    /// `None`: no finding of `kind` at all.
    expect: Option<&'static str>,
}

fn run_cases(lang: Language, cases: &[Case]) {
    for c in cases {
        let findings = check(lang, c.base, c.ours, c.theirs, c.merged);
        let of_kind: Vec<&Finding> = findings.iter().filter(|f| f.kind == c.kind).collect();
        match c.expect {
            Some(sym) => assert!(
                of_kind.iter().any(|f| f.symbol == sym),
                "{lang:?} {}: expected {:?} for `{sym}`, got {findings:#?}",
                c.name,
                c.kind
            ),
            None => assert!(
                of_kind.is_empty(),
                "{lang:?} {}: expected no {:?}, got {findings:#?}",
                c.name,
                c.kind
            ),
        }
    }
}

// ---------------------------------------------------------------- Python

const PY: &[Case] = &[
    Case {
        name: "rename vs new call",
        base: "def foo():\n    return 1\n\n\ndef main():\n    return 0\n",
        ours: "def bar():\n    return 1\n\n\ndef main():\n    return 0\n",
        theirs: "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n",
        merged: "def bar():\n    return 1\n\n\ndef main():\n    return foo()\n",
        kind: FindingKind::BrokenReference,
        expect: Some("foo"),
    },
    Case {
        name: "rename with callers updated",
        base: "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n",
        ours: "def bar():\n    return 1\n\n\ndef main():\n    return bar()\n",
        theirs: "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n\n\ndef other():\n    return 2\n",
        merged: "def bar():\n    return 1\n\n\ndef main():\n    return bar()\n\n\ndef other():\n    return 2\n",
        kind: FindingKind::BrokenReference,
        expect: None,
    },
    Case {
        name: "function and constant with one name",
        base: "def main():\n    return 0\n",
        ours: "def main():\n    return 0\n\n\ndef helper():\n    return 1\n",
        theirs: "def main():\n    return 0\n\n\nhelper = 2\n",
        merged: "def main():\n    return 0\n\n\ndef helper():\n    return 1\n\n\nhelper = 2\n",
        kind: FindingKind::DuplicateDefinition,
        expect: Some("helper"),
    },
    Case {
        name: "identical addition",
        base: "def main():\n    return 0\n",
        ours: "def main():\n    return 0\n\n\ndef helper():\n    return 1\n",
        theirs: "def main():\n    return 0\n\n\ndef helper():\n    return 1\n",
        merged: "def main():\n    return 0\n\n\ndef helper():\n    return 1\n",
        kind: FindingKind::DuplicateDefinition,
        expect: None,
    },
    Case {
        name: "same function edited on both sides",
        base: "def f(x):\n    a = x\n    b = 2\n    c = 3\n    return a + b + c\n",
        ours: "def f(x):\n    a = x + 1\n    b = 2\n    c = 3\n    return a + b + c\n",
        theirs: "def f(x):\n    a = x\n    b = 2\n    c = 4\n    return a + b + c\n",
        merged: "def f(x):\n    a = x + 1\n    b = 2\n    c = 4\n    return a + b + c\n",
        kind: FindingKind::BothEdited,
        expect: Some("f"),
    },
    Case {
        name: "different functions edited",
        base: "def f():\n    return 1\n\n\ndef g():\n    return 2\n",
        ours: "def f():\n    return 10\n\n\ndef g():\n    return 2\n",
        theirs: "def f():\n    return 1\n\n\ndef g():\n    return 20\n",
        merged: "def f():\n    return 10\n\n\ndef g():\n    return 20\n",
        kind: FindingKind::BothEdited,
        expect: None,
    },
    Case {
        name: "wrap in a block vs new call",
        base: "def foo():\n    return 1\n\n\ndef main():\n    return 0\n",
        ours: "if FLAG:\n\n    def foo():\n        return 1\n\n\ndef main():\n    return 0\n",
        theirs: "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n",
        merged: "if FLAG:\n\n    def foo():\n        return 1\n\n\ndef main():\n    return foo()\n",
        kind: FindingKind::BrokenReference,
        expect: None,
    },
    Case {
        // Flask b78b5a2: ours drops `__getattr__` and `import typing as t`,
        // theirs wraps `__getattr__` in `if not t.TYPE_CHECKING:`; a merge
        // that keeps the block and drops the import raises NameError.
        name: "removed import vs wrap that uses it",
        base: "import typing as t\n\nfrom .app import Flask\n\n\ndef __getattr__(name: str) -> t.Any:\n    raise AttributeError(name)\n",
        ours: "from .app import Flask\n",
        theirs: "import typing as t\n\nfrom .app import Flask\n\nif not t.TYPE_CHECKING:\n\n    def __getattr__(name: str) -> t.Any:\n        raise AttributeError(name)\n",
        merged: "from .app import Flask\n\nif not t.TYPE_CHECKING:\n\n    def __getattr__(name: str) -> t.Any:\n        raise AttributeError(name)\n",
        kind: FindingKind::BrokenReference,
        expect: Some("t"),
    },
    Case {
        name: "removed from-import vs new use",
        base: "from os import path, sep\n\n\ndef f():\n    return sep\n",
        ours: "from os import sep\n\n\ndef f():\n    return sep\n",
        theirs: "from os import path, sep\n\n\ndef f():\n    return path.join(sep)\n",
        merged: "from os import sep\n\n\ndef f():\n    return path.join(sep)\n",
        kind: FindingKind::BrokenReference,
        expect: Some("path"),
    },
    Case {
        name: "removed unused import, no new use",
        base: "import os\nimport sys\n\n\ndef f():\n    return sys.argv\n",
        ours: "import sys\n\n\ndef f():\n    return sys.argv\n",
        theirs: "import os\nimport sys\n\n\ndef f():\n    return sys.argv[1:]\n",
        merged: "import sys\n\n\ndef f():\n    return sys.argv[1:]\n",
        kind: FindingKind::BrokenReference,
        expect: None,
    },
    Case {
        name: "import re-added under the same name",
        base: "import typing as t\n\n\ndef f() -> t.Any:\n    return 1\n",
        ours: "import typing_extensions as t\n\n\ndef f() -> t.Any:\n    return 1\n",
        theirs: "import typing as t\n\n\ndef f() -> t.Any:\n    return 1\n\n\ndef g() -> t.Any:\n    return 2\n",
        merged: "import typing_extensions as t\n\n\ndef f() -> t.Any:\n    return 1\n\n\ndef g() -> t.Any:\n    return 2\n",
        kind: FindingKind::BrokenReference,
        expect: None,
    },
    // Bead yonk-emxk: a name the import-removing side still uses unbound
    // (a builtin or injected global) is not reported.
    Case {
        name: "removed import, removing side still uses the name unbound",
        base: "from helpers import approx\n\n\ndef test_a():\n    assert approx(1)\n",
        ours: "def test_a():\n    assert approx(1)\n",
        theirs: "from helpers import approx\n\n\ndef test_a():\n    assert approx(1)\n\n\ndef test_b():\n    assert approx(2)\n",
        merged: "def test_a():\n    assert approx(1)\n\n\ndef test_b():\n    assert approx(2)\n",
        kind: FindingKind::BrokenReference,
        expect: None,
    },
    // Bead yonk-mvsb: the removing side spells the name only as an
    // attribute or keyword argument, never bare: the import is lost.
    Case {
        name: "removed import, removing side keeps only members of that name",
        base: "from helpers import approx\n\n\ndef test_a():\n    assert approx(1)\n",
        ours: "def test_a():\n    assert m.approx(1, approx=2)\n",
        theirs: "from helpers import approx\n\n\ndef test_a():\n    assert approx(1)\n\n\ndef test_b():\n    assert approx(2)\n",
        merged: "def test_a():\n    assert m.approx(1, approx=2)\n\n\ndef test_b():\n    assert approx(2)\n",
        kind: FindingKind::BrokenReference,
        expect: Some("approx"),
    },
];

#[test]
fn python_checks() {
    run_cases(Language::Python, PY);
}

// ------------------------------------------------- JavaScript / TypeScript

const ECMA: &[Case] = &[
    Case {
        name: "delete vs new call",
        base: "function foo() {\n  return 1;\n}\n\nfunction main() {\n  return 0;\n}\n",
        ours: "function main() {\n  return 0;\n}\n",
        theirs: "function foo() {\n  return 1;\n}\n\nfunction main() {\n  return foo();\n}\n",
        merged: "function main() {\n  return foo();\n}\n",
        kind: FindingKind::BrokenReference,
        expect: Some("foo"),
    },
    Case {
        name: "delete without new uses",
        base: "function foo() {\n  return 1;\n}\n\nfunction main() {\n  return 0;\n}\n",
        ours: "function main() {\n  return 0;\n}\n",
        theirs: "function foo() {\n  return 1;\n}\n\nfunction main() {\n  return 5;\n}\n",
        merged: "function main() {\n  return 5;\n}\n",
        kind: FindingKind::BrokenReference,
        expect: None,
    },
    Case {
        name: "function and const with one name",
        base: "function main() {\n  return 0;\n}\n",
        ours: "function main() {\n  return 0;\n}\n\nfunction helper() {\n  return 1;\n}\n",
        theirs: "function main() {\n  return 0;\n}\n\nconst helper = 2;\n",
        merged: "function main() {\n  return 0;\n}\n\nfunction helper() {\n  return 1;\n}\n\nconst helper = 2;\n",
        kind: FindingKind::DuplicateDefinition,
        expect: Some("helper"),
    },
    Case {
        name: "different names added",
        base: "function main() {\n  return 0;\n}\n",
        ours: "function main() {\n  return 0;\n}\n\nfunction one() {\n  return 1;\n}\n",
        theirs: "function main() {\n  return 0;\n}\n\nfunction two() {\n  return 2;\n}\n",
        merged: "function main() {\n  return 0;\n}\n\nfunction one() {\n  return 1;\n}\n\nfunction two() {\n  return 2;\n}\n",
        kind: FindingKind::DuplicateDefinition,
        expect: None,
    },
    Case {
        name: "same method edited on both sides",
        base: "class A {\n  run(x) {\n    const a = x;\n    const b = 2;\n    const c = 3;\n    return a + b + c;\n  }\n}\n",
        ours: "class A {\n  run(x) {\n    const a = x + 1;\n    const b = 2;\n    const c = 3;\n    return a + b + c;\n  }\n}\n",
        theirs: "class A {\n  run(x) {\n    const a = x;\n    const b = 2;\n    const c = 4;\n    return a + b + c;\n  }\n}\n",
        merged: "class A {\n  run(x) {\n    const a = x + 1;\n    const b = 2;\n    const c = 4;\n    return a + b + c;\n  }\n}\n",
        kind: FindingKind::BothEdited,
        expect: Some("A.run"),
    },
    Case {
        name: "only one side edited",
        base: "function f() {\n  return 1;\n}\n",
        ours: "function f() {\n  return 2;\n}\n",
        theirs: "function f() {\n  return 1;\n}\n",
        merged: "function f() {\n  return 2;\n}\n",
        kind: FindingKind::BothEdited,
        expect: None,
    },
    // Bead yonk-emxk (nest f0c95c8): ours drops chai's `expect` import and
    // keeps calling `expect` (jest's global); theirs adds a test that calls
    // it too. The name is ambient on ours, not lost: no broken reference.
    Case {
        name: "removed import, removing side still uses the name unbound",
        base: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n",
        ours: "it('a', () => {\n  expect(1).toBe(1);\n});\n",
        theirs: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).toBe(2);\n});\n",
        merged: "it('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).toBe(2);\n});\n",
        kind: FindingKind::BrokenReference,
        expect: None,
    },
    // Control: the removing side dropped every use with the import, so the
    // other side's new use is a real break.
    Case {
        name: "removed import with all its uses vs new use",
        base: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n",
        ours: "it('a', () => {\n  return 1;\n});\n",
        theirs: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).toBe(2);\n});\n",
        merged: "it('a', () => {\n  return 1;\n});\n\nit('b', () => {\n  expect(2).toBe(2);\n});\n",
        kind: FindingKind::BrokenReference,
        expect: Some("expect"),
    },
    // Bead yonk-mvsb: a property `obj.expect` or a key `expect: 1` on the
    // removing side is not a use of the name `expect`: still a break.
    Case {
        name: "removed import, removing side keeps only properties of that name",
        base: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n",
        ours: "it('a', () => {\n  const o = { expect: 1 };\n  return o.expect;\n});\n",
        theirs: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).toBe(2);\n});\n",
        merged: "it('a', () => {\n  const o = { expect: 1 };\n  return o.expect;\n});\n\nit('b', () => {\n  expect(2).toBe(2);\n});\n",
        kind: FindingKind::BrokenReference,
        expect: Some("expect"),
    },
];

#[test]
fn javascript_checks() {
    run_cases(Language::JavaScript, ECMA);
}

#[test]
fn typescript_checks() {
    run_cases(Language::TypeScript, ECMA);
    run_cases(
        Language::TypeScript,
        &[
            Case {
                name: "renamed interface vs new use",
                base: "interface Opts {\n  a: number;\n}\n\nexport function f(): number {\n  return 1;\n}\n",
                ours: "interface Options {\n  a: number;\n}\n\nexport function f(): number {\n  return 1;\n}\n",
                theirs: "interface Opts {\n  a: number;\n}\n\nexport function f(o: Opts): number {\n  return o.a;\n}\n",
                merged: "interface Options {\n  a: number;\n}\n\nexport function f(o: Opts): number {\n  return o.a;\n}\n",
                kind: FindingKind::BrokenReference,
                expect: Some("Opts"),
            },
            Case {
                name: "removed named import vs new use",
                base: "import { a, b } from \"./m\";\n\nexport function f(): number {\n  return a();\n}\n",
                ours: "import { a } from \"./m\";\n\nexport function f(): number {\n  return a();\n}\n",
                theirs: "import { a, b } from \"./m\";\n\nexport function f(): number {\n  return a() + b();\n}\n",
                merged: "import { a } from \"./m\";\n\nexport function f(): number {\n  return a() + b();\n}\n",
                kind: FindingKind::BrokenReference,
                expect: Some("b"),
            },
            Case {
                name: "removed namespace import vs wrap that uses it",
                base: "import * as env from \"./env\";\n\nexport function f(): number {\n  return 1;\n}\n",
                ours: "export function g(): number {\n  return 2;\n}\n",
                theirs: "import * as env from \"./env\";\n\nif (env.DEBUG) {\n  function f(): number {\n    return 1;\n  }\n}\n",
                merged: "export function g(): number {\n  return 2;\n}\n\nif (env.DEBUG) {\n  function f(): number {\n    return 1;\n  }\n}\n",
                kind: FindingKind::BrokenReference,
                expect: Some("env"),
            },
            Case {
                name: "same typed function added identically",
                base: "export const x: number = 1;\n",
                ours: "export const x: number = 1;\n\nexport function g(): string {\n  return \"g\";\n}\n",
                theirs: "export const x: number = 1;\n\nexport function g(): string {\n  return \"g\";\n}\n",
                merged: "export const x: number = 1;\n\nexport function g(): string {\n  return \"g\";\n}\n",
                kind: FindingKind::DuplicateDefinition,
                expect: None,
            },
        ],
    );
}

// -------------------------------------------------------------------- Go

const GO: &[Case] = &[
    Case {
        name: "delete vs new call",
        base: "package p\n\nfunc Foo() int { return 1 }\n\nfunc Main() int { return 0 }\n",
        ours: "package p\n\nfunc Main() int { return 0 }\n",
        theirs: "package p\n\nfunc Foo() int { return 1 }\n\nfunc Main() int { return Foo() }\n",
        merged: "package p\n\nfunc Main() int { return Foo() }\n",
        kind: FindingKind::BrokenReference,
        expect: Some("Foo"),
    },
    Case {
        name: "renamed method with callers updated",
        base: "package p\n\ntype T struct{}\n\nfunc (t T) Run() int { return 1 }\n\nfunc Main(t T) int { return t.Run() }\n",
        ours: "package p\n\ntype T struct{}\n\nfunc (t T) Start() int { return 1 }\n\nfunc Main(t T) int { return t.Start() }\n",
        theirs: "package p\n\ntype T struct{}\n\nfunc (t T) Run() int { return 1 }\n\nfunc Main(t T) int { return t.Run() }\n\nfunc Other() int { return 2 }\n",
        merged: "package p\n\ntype T struct{}\n\nfunc (t T) Start() int { return 1 }\n\nfunc Main(t T) int { return t.Start() }\n\nfunc Other() int { return 2 }\n",
        kind: FindingKind::BrokenReference,
        expect: None,
    },
    Case {
        name: "func and var with one name",
        base: "package p\n\nfunc Main() int { return 0 }\n",
        ours: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n",
        theirs: "package p\n\nfunc Main() int { return 0 }\n\nvar Helper = 2\n",
        merged: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n\nvar Helper = 2\n",
        kind: FindingKind::DuplicateDefinition,
        expect: Some("Helper"),
    },
    Case {
        name: "identical addition",
        base: "package p\n\nfunc Main() int { return 0 }\n",
        ours: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n",
        theirs: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n",
        merged: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n",
        kind: FindingKind::DuplicateDefinition,
        expect: None,
    },
    // Prometheus f6beddd492fd: both sides added a different
    // `labelNameRequiresQuoting`, the human merge kept one. Nothing is
    // defined twice, so no duplicate (it used to block the merge), only a
    // review hint.
    Case {
        name: "different additions resolved to one",
        base: "package p\n\nfunc Main() int { return 0 }\n",
        ours: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper(x int) int { return x }\n",
        theirs: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n",
        merged: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n",
        kind: FindingKind::DuplicateDefinition,
        expect: None,
    },
    Case {
        name: "different additions resolved to one, review hint",
        base: "package p\n\nfunc Main() int { return 0 }\n",
        ours: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper(x int) int { return x }\n",
        theirs: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n",
        merged: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n",
        kind: FindingKind::BothEdited,
        expect: Some("Helper"),
    },
    Case {
        name: "different additions both kept",
        base: "package p\n\nfunc Main() int { return 0 }\n",
        ours: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper(x int) int { return x }\n",
        theirs: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper() int { return 1 }\n",
        merged: "package p\n\nfunc Main() int { return 0 }\n\nfunc Helper(x int) int { return x }\n\nfunc Helper() int { return 1 }\n",
        kind: FindingKind::DuplicateDefinition,
        expect: Some("Helper"),
    },
    Case {
        name: "same function edited on both sides",
        base: "package p\n\nfunc F(x int) int {\n\ta := x\n\tb := 2\n\tc := 3\n\treturn a + b + c\n}\n",
        ours: "package p\n\nfunc F(x int) int {\n\ta := x + 1\n\tb := 2\n\tc := 3\n\treturn a + b + c\n}\n",
        theirs: "package p\n\nfunc F(x int) int {\n\ta := x\n\tb := 2\n\tc := 4\n\treturn a + b + c\n}\n",
        merged: "package p\n\nfunc F(x int) int {\n\ta := x + 1\n\tb := 2\n\tc := 4\n\treturn a + b + c\n}\n",
        kind: FindingKind::BothEdited,
        expect: Some("F"),
    },
    Case {
        name: "both made the same edit",
        base: "package p\n\nfunc F() int { return 1 }\n",
        ours: "package p\n\nfunc F() int { return 2 }\n",
        theirs: "package p\n\nfunc F() int { return 2 }\n",
        merged: "package p\n\nfunc F() int { return 2 }\n",
        kind: FindingKind::BothEdited,
        expect: None,
    },
    Case {
        name: "removed import vs new use",
        base: "package p\n\nimport (\n\t\"fmt\"\n\t\"strings\"\n)\n\nfunc F() string { return strings.ToUpper(\"a\") }\n",
        ours: "package p\n\nimport (\n\t\"strings\"\n)\n\nfunc F() string { return strings.ToUpper(\"a\") }\n",
        theirs: "package p\n\nimport (\n\t\"fmt\"\n\t\"strings\"\n)\n\nfunc F() string { return fmt.Sprint(strings.ToUpper(\"a\")) }\n",
        merged: "package p\n\nimport (\n\t\"strings\"\n)\n\nfunc F() string { return fmt.Sprint(strings.ToUpper(\"a\")) }\n",
        kind: FindingKind::BrokenReference,
        expect: Some("fmt"),
    },
];

#[test]
fn go_checks() {
    run_cases(Language::Go, GO);
    // `init` and `_` may be defined many times in one package.
    run_cases(
        Language::Go,
        &[
            Case {
                name: "init added on both sides",
                base: "package p\n",
                ours: "package p\n\nfunc init() { a() }\n",
                theirs: "package p\n\nfunc init() { b() }\n",
                merged: "package p\n\nfunc init() { a() }\n\nfunc init() { b() }\n",
                kind: FindingKind::DuplicateDefinition,
                expect: None,
            },
            Case {
                name: "blank var added on both sides",
                base: "package p\n",
                ours: "package p\n\nvar _ I = (*T)(nil)\n",
                theirs: "package p\n\nvar _ J = (*T)(nil)\n",
                merged: "package p\n\nvar _ I = (*T)(nil)\n\nvar _ J = (*T)(nil)\n",
                kind: FindingKind::DuplicateDefinition,
                expect: None,
            },
        ],
    );
}

// ------------------------------------------------------------ cross-file

#[test]
fn cross_file_use_of_deleted_python_function() {
    let files = [
        FileVersions {
            path: "pkg/a.py",
            base: "def helper():\n    return 1\n\n\ndef keep():\n    return 0\n",
            ours: "def keep():\n    return 0\n",
            theirs: "def helper():\n    return 1\n\n\ndef keep():\n    return 0\n",
            merged: "def keep():\n    return 0\n",
        },
        FileVersions {
            path: "pkg/b.py",
            base: "def main():\n    return 0\n",
            ours: "def main():\n    return 0\n",
            theirs: "from pkg.a import helper\n\n\ndef main():\n    return helper()\n",
            merged: "from pkg.a import helper\n\n\ndef main():\n    return helper()\n",
        },
    ];
    let findings = check_merge(&files);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    let f = &findings[0];
    assert_eq!(f.kind, FindingKind::BrokenReference);
    assert_eq!(f.path.as_deref(), Some("pkg/b.py"));
    assert_eq!(f.symbol, "helper");
    assert_eq!(f.side, Some(MergeSide::Ours));
    assert!(f.to_string().starts_with("pkg/b.py: broken-reference: "));
}

#[test]
fn cross_file_move_is_not_a_break() {
    // Ours moved `helper` from a.py to c.py; theirs added a use in b.py.
    let files = [
        FileVersions {
            path: "a.py",
            base: "def helper():\n    return 1\n",
            ours: "",
            theirs: "def helper():\n    return 1\n",
            merged: "",
        },
        FileVersions {
            path: "c.py",
            base: "",
            ours: "def helper():\n    return 1\n",
            theirs: "",
            merged: "def helper():\n    return 1\n",
        },
        FileVersions {
            path: "b.py",
            base: "x = 1\n",
            ours: "x = 1\n",
            theirs: "x = helper()\n",
            merged: "x = helper()\n",
        },
    ];
    let findings = check_merge(&files);
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn unparseable_file_may_still_define_the_symbol() {
    let files = [
        FileVersions {
            path: "a.go",
            base: "package p\n\nfunc Foo() int { return 1 }\n",
            ours: "package p\n",
            theirs: "package p\n\nfunc Foo() int { return 1 }\n",
            merged: "package p\n",
        },
        FileVersions {
            path: "b.go",
            base: "package p\n\nfunc Main() int { return 0 }\n",
            ours: "package p\n\nfunc Main() int { return 0 }\n",
            theirs: "package p\n\nfunc Main() int { return Foo() }\n",
            merged: "package p\n\nfunc Main() int { return Foo() }\n",
        },
    ];
    assert_eq!(check_merge(&files).len(), 1);
    // A file Yonk can't parse that mentions `Foo` suppresses the finding.
    let mut with_opaque = files.to_vec();
    with_opaque.push(FileVersions {
        path: "gen/foo.c",
        base: "",
        ours: "",
        theirs: "",
        merged: "int Foo(void) { return 1; }\n",
    });
    assert!(check_merge(&with_opaque).is_empty());

    // Only whole-word mentions count: `Foobar` and `aFoo` don't suppress it.
    let mut with_readme = files.to_vec();
    with_readme.push(FileVersions {
        path: "README.md",
        base: "",
        ours: "",
        theirs: "",
        merged: "Foobar and aFoo are unrelated.\n",
    });
    assert_eq!(check_merge(&with_readme).len(), 1);
}

#[test]
fn go_duplicate_across_files_of_one_package() {
    let file =
        |path, ours: &'static str, theirs: &'static str, merged: &'static str| FileVersions {
            path,
            base: "package p\n",
            ours,
            theirs,
            merged,
        };
    let def = "package p\n\nfunc Helper() int { return 1 }\n";
    let other = "package p\n\nfunc Helper() int { return 2 }\n";
    let same_dir = [
        file("p/a.go", def, "package p\n", def),
        file("p/b.go", "package p\n", other, other),
    ];
    let findings = check_merge(&same_dir);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0].kind, FindingKind::DuplicateDefinition);
    assert_eq!(findings[0].symbol, "Helper");

    let other_dirs = [
        file("p/a.go", def, "package p\n", def),
        file("q/b.go", "package p\n", other, other),
    ];
    assert!(check_merge(&other_dirs).is_empty());

    let ext_test = [
        file("p/a.go", def, "package p\n", def),
        file("p/a_test.go", "package p\n", other, other),
    ];
    assert!(check_merge(&ext_test).is_empty());

    // Python modules are separate namespaces: no cross-file duplicate.
    let py = [
        FileVersions {
            path: "a.py",
            base: "",
            ours: "def helper():\n    return 1\n",
            theirs: "",
            merged: "def helper():\n    return 1\n",
        },
        FileVersions {
            path: "b.py",
            base: "",
            ours: "",
            theirs: "def helper():\n    return 2\n",
            merged: "def helper():\n    return 2\n",
        },
    ];
    assert!(check_merge(&py).is_empty());
}

// ---------------------------------------------------------- robustness

#[test]
fn conflicted_or_broken_input_yields_no_findings() {
    let base = "def f():\n    return 1\n";
    let ours = "def f():\n    return 2\n";
    let theirs = "def f():\n    return 3\n";
    let merged = "def f():\n<<<<<<< ours\n    return 2\n=======\n    return 3\n>>>>>>> theirs\n";
    assert!(check(Language::Python, base, ours, theirs, merged).is_empty());
    assert!(check(Language::Go, "func (", ")", "", "\u{0}").is_empty());
    assert!(check(Language::TypeScript, "", "", "", "").is_empty());
}

#[test]
fn oversized_files_are_skipped() {
    let big = format!("x = 1\n{}", "# pad\n".repeat(MAX_FILE_BYTES / 6 + 1));
    assert!(check(Language::Python, "", &big, "", &big).is_empty());
}

#[test]
fn deeply_nested_input_does_not_overflow() {
    let deep = format!("x = {}1{}\n", "(".repeat(5000), ")".repeat(5000));
    // Must return (findings or not) without a stack overflow.
    let _ = check(Language::Python, "", &deep, "", &deep);
}

#[test]
fn findings_are_sorted_and_serializable() {
    let c = &PY[0];
    let findings = check(Language::Python, c.base, c.ours, c.theirs, c.merged);
    let mut sorted = findings.clone();
    sorted.sort();
    assert_eq!(findings, sorted);
    let json = serde_json::to_string(&findings).expect("serializes");
    assert!(json.contains("\"kind\":\"broken-reference\""), "{json}");
    assert!(json.contains("\"side\":\"ours\""), "{json}");
}

#[test]
fn name_helpers() {
    assert_eq!(strip_dup_suffix("foo#2"), "foo");
    assert_eq!(strip_dup_suffix("a#b"), "a#b");
    assert_eq!(simple_name("A.run"), Some("run"));
    assert_eq!(simple_name("A.get x"), Some("x"));
    assert_eq!(simple_name("Buf.field len"), Some("len"));
    assert_eq!(simple_name("if not t.TYPE_CHECKING/f"), Some("f"));
    assert_eq!(simple_name("try/except E/C.m"), Some("m"));
    assert_eq!(simple_name("default"), None);
    assert_eq!(simple_name("\"mod\""), None);
    // A JavaScript private name keeps its `#`: `k` is another member.
    for (name, want) in [
        ("C.#k", Some("#k")),
        ("C.get #k", Some("#k")),
        ("C.set #k", Some("#k")),
        ("C.k", Some("k")),
        ("#", None),
        ("##k", None),
        ("#2", None),
    ] {
        assert_eq!(simple_name(name), want, "{name}");
    }
    // Only the parser's `#<digits>` suffix is stripped, never the private name.
    assert_eq!(strip_dup_suffix("C.#k"), "C.#k");
    assert_eq!(strip_dup_suffix("C.#k#2"), "C.#k");
    assert!(mentions("x Foo y", "Foo"));
    assert!(mentions("Foo", "Foo"));
    assert!(!mentions("Foobar aFoo", "Foo"));
    assert!(mentions("é Foo", "Foo"));
}

/// Every check case for every language, run once, with its findings.
fn all_findings() -> Vec<Vec<Finding>> {
    let langs: &[(Language, &[Case])] = &[
        (Language::Python, PY),
        (Language::TypeScript, ECMA),
        (Language::Tsx, ECMA),
        (Language::JavaScript, ECMA),
        (Language::Go, GO),
    ];
    let mut out = Vec::new();
    for (lang, cases) in langs {
        for c in *cases {
            out.push(check(*lang, c.base, c.ours, c.theirs, c.merged));
        }
    }
    // A JSX file passed as TypeScript takes the TSX retry.
    let jsx = "export function App() {\n  return <div>hi</div>;\n}\n";
    out.push(check(Language::TypeScript, "", jsx, "", jsx));
    out
}

#[test]
fn checks_reuse_the_cached_parsers() {
    let created = || crate::parse::PARSERS_CREATED.with(|n| n.get());
    // Warm up: this thread creates at most one parser per grammar.
    let before = created();
    let first = all_findings();
    assert!(created() - before <= 5, "created {}", created() - before);
    // Later rounds create none and give the same findings.
    let warm = created();
    for round in 0..3 {
        assert_eq!(all_findings(), first, "round {round}");
    }
    assert_eq!(created(), warm, "checks built new parsers");
}

#[test]
fn identifier_scans_go_through_the_parser_cache() {
    let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
    let c = &PY[0];
    let before = parses();
    check(Language::Python, c.base, c.ours, c.theirs, c.merged);
    // Four entity parses. The identifier scans of the removing side (ours
    // renamed `foo`) and of merged walk the trees kept from those parses.
    assert_eq!(parses() - before, 4);
}

/// Parses `check` runs for one merge of one Python file.
fn parses_for(base: &str, ours: &str, theirs: &str, merged: &str) -> usize {
    let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
    let before = parses();
    check(Language::Python, base, ours, theirs, merged);
    parses() - before
}

#[test]
fn each_version_is_parsed_once() {
    // (name, base, ours, theirs, merged, parses)
    let cases: &[(&str, &str, &str, &str, &str, usize)] = &[
        (
            "both edit different functions",
            "def f():\n    return 1\n\n\ndef g():\n    return 1\n",
            "def f():\n    return 2\n\n\ndef g():\n    return 1\n",
            "def f():\n    return 1\n\n\ndef g():\n    return 2\n",
            "def f():\n    return 2\n\n\ndef g():\n    return 2\n",
            4,
        ),
        (
            "both edit one function",
            "def f():\n    return 1\n",
            "def f():\n    return 2\n",
            "def f():\n    return 3\n",
            "def f():\n    return 4\n",
            4,
        ),
        (
            "both add a function",
            "",
            "def a():\n    return 1\n",
            "def b():\n    return 1\n",
            "def a():\n    return 1\n\n\ndef b():\n    return 1\n",
            4,
        ),
        (
            "rename everywhere: ours and merged scanned without reparsing",
            "def foo():\n    return 1\n\n\ndef baz():\n    return 1\n",
            "def bar():\n    return 1\n\n\ndef qux():\n    return 1\n",
            "def foo():\n    return foo()\n\n\ndef baz():\n    return baz()\n",
            "def bar():\n    return foo()\n\n\ndef qux():\n    return baz()\n",
            4,
        ),
    ];
    for (name, base, ours, theirs, merged, want) in cases {
        assert_eq!(parses_for(base, ours, theirs, merged), *want, "{name}");
    }
    // The last case still reports both broken references.
    let (_, base, ours, theirs, merged, _) = cases[3];
    let found: Vec<String> = check(Language::Python, base, ours, theirs, merged)
        .into_iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .map(|f| f.symbol)
        .collect();
    assert_eq!(found, ["baz", "foo"]);
}

#[test]
fn a_failed_identifier_scan_reports_nothing() {
    let c = &PY[0];
    let lang = Language::Python;
    let src = [c.base, c.ours, c.theirs, c.merged];
    let analysis = || analyze(lang, None, src).expect("parses");
    // Control: with working scans the break is found.
    assert!(!run(&[analysis()], &[], &Default::default()).is_empty());
    // A merged-text scan that fails must not turn into "no uses", nor into a
    // finding: the name is skipped.
    let failed = analysis();
    failed.refs[MERGED].set(None).expect("not scanned yet");
    let findings = run(&[failed], &[], &Default::default());
    assert!(
        findings
            .iter()
            .all(|f| f.kind != FindingKind::BrokenReference),
        "{findings:#?}"
    );
}

#[test]
fn identifier_scans_reuse_the_entity_parse_trees() {
    // (name, lang, base, ours, theirs, merged): every case reaches the
    // identifier scan (a symbol is removed) and must still parse each
    // version exactly once, the TSX retry counting as its own parse.
    let jsx_merged = "export function bar() {\n  return <div>{foo()}</div>;\n}\n";
    let cases: &[(&str, Language, &str, &str, &str, &str, usize)] = &[
        (
            "python rename",
            Language::Python,
            PY[0].base,
            PY[0].ours,
            PY[0].theirs,
            PY[0].merged,
            4,
        ),
        (
            "typescript rename",
            Language::TypeScript,
            "export function foo() {\n  return 1;\n}\n",
            "export function bar() {\n  return 1;\n}\n",
            "export function foo() {\n  return foo();\n}\n",
            "export function bar() {\n  return foo();\n}\n",
            4,
        ),
        (
            // Ours and merged hold JSX in a .ts file: each fails as
            // TypeScript and retries as TSX (two parses each).
            "typescript rename with JSX takes the TSX retry",
            Language::TypeScript,
            "export function foo() {\n  return 1;\n}\n",
            "export function bar() {\n  return <div />;\n}\n",
            "export function foo() {\n  return foo();\n}\n",
            jsx_merged,
            6,
        ),
    ];
    for (name, lang, base, ours, theirs, merged, want) in cases {
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        let before = parses();
        let found: Vec<String> = check(*lang, base, ours, theirs, merged)
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .map(|f| f.symbol)
            .collect();
        assert_eq!(parses() - before, *want, "{name}");
        assert_eq!(found, ["foo"], "{name}");
    }
}

#[test]
fn a_missing_tree_reports_nothing() {
    let c = &PY[0];
    let src = [c.base, c.ours, c.theirs, c.merged];
    let mut analysis = analyze(Language::Python, None, src).expect("parses");
    // Base's tree is kept: the import and dropped-definition checks scan it.
    assert!(analysis.trees[BASE].is_some());
    assert!(analysis.trees[MERGED].is_some());
    // Without merged's tree the name can't be counted: it must be skipped,
    // not read as "no uses".
    analysis.trees[MERGED] = None;
    let findings = run(&[analysis], &[], &Default::default());
    assert!(
        findings
            .iter()
            .all(|f| f.kind != FindingKind::BrokenReference),
        "{findings:#?}"
    );
}

#[test]
fn a_failed_reparse_reports_nothing() {
    let rust = Language::from_path(std::path::Path::new("a.rs")).expect("Rust");
    let (t, s) = ("trait T {\n    fn a();\n}\n", "struct S;\n");
    let t2 = "trait T {\n    fn a();\n    fn b();\n}\n";
    let i = "impl T for S {\n    fn a() {}\n}\n";
    let c = &PY[0];
    let go = |method: &str, add: &str| {
        format!("package p\n\ntype I interface {{\n\tA()\n{method}}}\n{add}")
    };
    let added = "\ntype S struct{}\n\nfunc (S) A() {}\n\nvar _ I = S{}\n";
    let cases: [(&str, Language, [String; 4]); 3] = [
        (
            "python rename",
            Language::Python,
            [c.base, c.ours, c.theirs, c.merged].map(str::to_string),
        ),
        (
            "rust trait",
            rust,
            [
                format!("{t}{s}"),
                format!("{t2}{s}"),
                format!("{t}{s}{i}"),
                format!("{t2}{s}{i}"),
            ],
        ),
        (
            "go interface",
            Language::Go,
            [
                go("", ""),
                go("\tB()\n", ""),
                go("", added),
                go("\tB()\n", added),
            ],
        ),
    ];
    for (name, lang, src) in &cases {
        let dropped = |src: [&'static str; 4]| {
            let mut a = analyze(*lang, Some("p/a"), src).expect("parses");
            a.trees = Default::default();
            a.reparse = true;
            a
        };
        // Leaked for the test: `src` below is swapped after the analysis.
        let src = src
            .each_ref()
            .map(|s| &*Box::leak(s.clone().into_boxed_str()));
        let breaks = |a: FileAnalysis| {
            let mut found = run(&[a], &[], &Default::default());
            found.retain(|f| f.kind != FindingKind::BothEdited);
            found
        };
        // Control: parsed again, the break is found.
        assert!(!breaks(dropped(src)).is_empty(), "{name}");
        for v in [BASE, OURS, THEIRS, MERGED] {
            let mut failed = dropped(src);
            // It no longer parses, but still has every name in it.
            failed.src[v] = Box::leak(format!("{}\n)(\n", src[v]).into_boxed_str());
            assert!(failed.tree(v).is_none(), "{name}: version {v}");
            let found = breaks(failed);
            // The Python break needs no tree of base or theirs.
            let unknown = *name != "python rename" || v == OURS || v == MERGED;
            assert!(
                !unknown || found.is_empty(),
                "{name}: version {v}: {found:#?}"
            );
        }
    }
}

#[test]
fn imports_are_scanned_only_when_a_side_changed_them() {
    // Unchanged imports: no extra scan (four entity parses).
    let base = "import os\n\n\ndef f():\n    return 1\n";
    let ours = "import os\n\n\ndef f():\n    return 2\n";
    assert_eq!(parses_for(base, ours, base, ours), 4);
    // Ours removed an import: base, ours, theirs and merged are scanned,
    // walking the trees kept from the entity parses.
    let ours = "def f():\n    return 1\n";
    let theirs = "import os\n\n\ndef f():\n    return os.sep\n";
    let merged = "def f():\n    return os.sep\n";
    assert_eq!(parses_for(base, ours, theirs, merged), 4);
    let found = check(Language::Python, base, ours, theirs, merged);
    assert!(found.iter().any(|f| f.symbol == "os"), "{found:#?}");
}

#[test]
fn identifier_offsets_skip_comments_and_strings() {
    let src = "function add(a, b) { return a + b; }\n// add(1)\nconst s = \"add\";\nadd(1, 2);\nobj.add(3);\nadder(4);\n";
    let got = identifier_offsets(Language::JavaScript, src, "add").unwrap();
    let want: Vec<usize> = vec![
        src.find("add(a").unwrap(),
        src.find("add(1, 2)").unwrap(),
        src.find("add(3)").unwrap(),
    ];
    assert_eq!(got, want);
    assert_eq!(
        identifier_offsets(Language::Python, "# add\nx = 'add'\n", "add"),
        Some(vec![])
    );
    assert_eq!(
        identifier_offsets(Language::Python, "add = 1\n", ""),
        Some(vec![])
    );
    let big = "x".repeat(MAX_FILE_BYTES + 1);
    assert_eq!(identifier_offsets(Language::Python, &big, "x"), None);
}

// ------------------------------------------- cross-file dropped definitions

/// `tests/fixtures/go_crossfile_dropped_field`: prometheus f6beddd492fd. Read
/// the test file from the case itself and its companions from `crossfile/`.
fn prometheus_case() -> Vec<(String, [String; 4])> {
    let dir =
        crate::test_support::manifest_dir().join("../../tests/fixtures/go_crossfile_dropped_field");
    let read = |p: std::path::PathBuf| {
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    };
    let mut files = vec![(
        "cmd/prometheus/features_test.go".to_string(),
        ["base", "ours", "theirs", "expected"].map(|v| read(dir.join(format!("{v}.go")))),
    )];
    for path in ["cmd/prometheus/main.go", "promql/parser/parse.go"] {
        files.push((
            path.to_string(),
            ["base", "ours", "theirs", "merged"]
                .map(|v| read(dir.join("crossfile").join(v).join(path))),
        ));
    }
    files
}

/// `tests/fixtures/ts_crossfile_npm_dep_removed`: nestjs/swagger
/// 0b244611a479. The source uses Yonk's clean merge; the manifest is the
/// human's resolution, without lodash.
fn swagger_case() -> Vec<(String, [String; 4])> {
    let dir = crate::test_support::manifest_dir()
        .join("../../tests/fixtures/ts_crossfile_npm_dep_removed");
    let read = |p: std::path::PathBuf| {
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    };
    vec![
        (
            "lib/services/mimetype-content-wrapper.ts".to_string(),
            ["base", "ours", "theirs", "expected"].map(|v| read(dir.join(format!("{v}.ts")))),
        ),
        (
            "package.json".to_string(),
            ["base", "ours", "theirs", "merged"]
                .map(|v| read(dir.join("crossfile").join(v).join("package.json"))),
        ),
    ]
}

fn versions(files: &[(String, [String; 4])]) -> Vec<FileVersions<'_>> {
    files
        .iter()
        .map(|(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect()
}

#[test]
fn prometheus_resolution_dropped_a_field_the_kept_test_reads() {
    let files = prometheus_case();
    let findings = check_merge(&versions(&files));
    let broken: Vec<&Finding> = findings
        .iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .collect();
    assert_eq!(broken.len(), 1, "{findings:#?}");
    let f = broken[0];
    assert_eq!(f.path.as_deref(), Some("cmd/prometheus/features_test.go"));
    assert_eq!(f.symbol, "EnableUnquotedUTF8Names");
    assert_eq!(f.side, None);
    assert!(f.message.contains("defined by ours"), "{}", f.message);
}

#[test]
fn prometheus_merge_that_keeps_the_field_is_not_a_break() {
    // Git's own merge of parse.go keeps ours' field, and a resolution of
    // main.go that keeps ours' case still sets it: nothing is dangling.
    let mut files = prometheus_case();
    for (_, v) in files.iter_mut().skip(1) {
        v[3] = v[1].clone();
    }
    let findings = check_merge(&versions(&files));
    assert!(
        findings
            .iter()
            .all(|f| f.kind != FindingKind::BrokenReference),
        "{findings:#?}"
    );
}

#[test]
fn swagger_merge_keeps_a_lodash_import_ours_removed_from_package_json() {
    let files = swagger_case();
    let [base, ours, theirs, _] = &files[0].1;
    assert!(
        !crate::line::merge_lines(base, ours, theirs, &crate::line::Labels::default()).is_clean(),
        "the fixture must remain a case where git's line merge conflicts"
    );
    let findings = check_merge(&versions(&files));
    let broken: Vec<&Finding> = findings
        .iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .collect();
    assert_eq!(broken.len(), 1, "{findings:#?}");
    let f = broken[0];
    assert_eq!(f.symbol, "lodash");
    assert_eq!(
        f.path.as_deref(),
        Some("lib/services/mimetype-content-wrapper.ts")
    );
    assert_eq!(f.side, Some(MergeSide::Ours));
    let rendered = f.to_string();
    assert!(
        rendered.contains(
            "ours removed `lodash` from package.json, but theirs added an import of it that the \
             merge kept"
        ),
        "{rendered}"
    );
}

#[test]
fn swagger_human_resolution_is_not_a_break() {
    let mut files = swagger_case();
    let path = crate::test_support::manifest_dir()
        .join("../../tests/fixtures/ts_crossfile_npm_dep_removed/merged.ts");
    files[0].1[3] =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let findings = check_merge(&versions(&files));
    assert!(
        findings.iter().all(|f| f.symbol != "lodash"),
        "{findings:#?}"
    );
}

#[test]
fn swagger_merge_that_keeps_lodash_is_not_a_break() {
    let mut files = swagger_case();
    files[1].1[3] = files[1].1[2].clone();
    let findings = check_merge(&versions(&files));
    assert!(findings.is_empty(), "{findings:#?}");
}

#[test]
fn go_field_removed_in_another_file_is_a_break() {
    let s = |fields: &str| format!("package p\n\ntype Opts struct {{\n{fields}}}\n");
    let (with, without) = (s("\tA bool\n\tB bool\n"), s("\tA bool\n"));
    let use_b = "package p\n\nfunc f(o Opts) bool { return o.B }\n";
    let no_use = "package p\n\nfunc f(o Opts) bool { return o.A }\n";
    let files = [
        FileVersions {
            path: "p/opts.go",
            base: &with,
            ours: &with,
            theirs: &without,
            merged: &without,
        },
        FileVersions {
            path: "p/f.go",
            base: no_use,
            ours: use_b,
            theirs: no_use,
            merged: use_b,
        },
    ];
    let findings = check_merge(&files);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0].path.as_deref(), Some("p/f.go"));
    assert_eq!(findings[0].symbol, "B");
    assert_eq!(findings[0].side, Some(MergeSide::Theirs));

    // The field moved to another struct in another file: still defined.
    let moved = "package p\n\ntype More struct {\n\tB bool\n}\n";
    let mut kept = files.to_vec();
    kept.push(FileVersions {
        path: "p/more.go",
        base: "",
        ours: "",
        theirs: moved,
        merged: moved,
    });
    assert!(check_merge(&kept).is_empty(), "{:#?}", check_merge(&kept));

    // Theirs renamed the field and every use; ours added none: no break.
    let renamed = s("\tA bool\n\tC bool\n");
    let use_c = "package p\n\nfunc f(o Opts) bool { return o.C }\n";
    let rename = [
        FileVersions {
            path: "p/opts.go",
            base: &with,
            ours: &with,
            theirs: &renamed,
            merged: &renamed,
        },
        FileVersions {
            path: "p/f.go",
            base: use_b,
            ours: use_b,
            theirs: use_c,
            merged: use_c,
        },
    ];
    assert!(
        check_merge(&rename).is_empty(),
        "{:#?}",
        check_merge(&rename)
    );
}

#[test]
fn added_function_dropped_by_the_resolution_is_a_break() {
    let files = [
        FileVersions {
            path: "a.py",
            base: "def keep():\n    return 0\n",
            ours: "def keep():\n    return 0\n\n\ndef helper():\n    return 1\n",
            theirs: "def keep():\n    return 2\n",
            merged: "def keep():\n    return 2\n",
        },
        FileVersions {
            path: "b.py",
            base: "x = 1\n",
            ours: "from a import helper\n\nx = helper()\n",
            theirs: "x = 1\n",
            merged: "from a import helper\n\nx = helper()\n",
        },
    ];
    let findings = check_merge(&files);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0].path.as_deref(), Some("b.py"));
    assert_eq!(findings[0].symbol, "helper");
    assert_eq!(findings[0].side, None);

    // The usual merge keeps the definition: no finding.
    let mut kept = files.to_vec();
    kept[0].merged = "def keep():\n    return 2\n\n\ndef helper():\n    return 1\n";
    assert!(check_merge(&kept).is_empty(), "{:#?}", check_merge(&kept));
}

/// Bead yonk-mvsb: which identifiers are bare uses of a name in scope, and
/// which only name a member or key of something else.
#[test]
fn bare_uses_skip_members_and_keys() {
    let cases: &[(Language, &str, usize)] = &[
        (
            Language::TypeScript,
            "b(1);\nconst x = { b };\nlet y: b;\n",
            3,
        ),
        (
            Language::TypeScript,
            "o.b(1);\nconst x = { b: 1 };\nclass C { b() {} #b = 1; }\nlet y: ns.b;\n",
            0,
        ),
        (Language::JavaScript, "o.b;\nf(b);\n", 1),
        (Language::Python, "b(1)\nx = [b]\n", 2),
        (Language::Python, "o.b(1)\nf(b=1)\n", 0),
        (
            Language::Go,
            "package p\n\nvar x = b(1)\nvar y = T{B: b}\n",
            2,
        ),
        (
            Language::Go,
            "package p\n\nvar x = o.b(1)\nvar y = T{b: 1}\n",
            0,
        ),
    ];
    for (lang, src, n) in cases {
        let parsed = crate::parse::parse_with_tree(*lang, src).unwrap();
        let uses = super::bare_uses(*lang, &parsed.tree, src, &["b"]).unwrap();
        assert_eq!(uses.len(), *n, "{lang:?}: {src}");
        for (name, at) in uses {
            assert_eq!(&src[at..at + 1], name);
        }
    }
}

/// Bead yonk-6fm5: an import one side dropped while still using the name
/// as a global, with new bare uses on the other side written for the
/// import (chai's `.to.equal` under the runner's `expect`), is reported
/// only by the strict rule that validates a clean entity merge. `yonk
/// check` ([`check`]) keeps yonk-emxk's rule: the name is still bound, and
/// vitest's global `expect` takes chai's API, so it is no broken reference.
#[test]
fn rebound_import_is_validation_only() {
    let base = "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n";
    let ours = "it('a', () => {\n  expect(1).toBe(1);\n});\n";
    let theirs = "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).to.equal(2);\n});\n";
    let merged = "it('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).to.equal(2);\n});\n";
    let broken = |fs: Vec<Finding>| {
        fs.into_iter()
            .any(|f| f.kind == FindingKind::BrokenReference && f.symbol == "expect")
    };
    let src = [base, ours, theirs, merged];
    for lang in [Language::TypeScript, Language::JavaScript] {
        assert!(!broken(check(lang, base, ours, theirs, merged)), "{lang:?}");
        assert!(
            broken(check_parsed_strict(lang, src, [None; 4])),
            "{lang:?}"
        );
    }
}

/// Bead yonk-c8zn: `yonk check`'s multi-file path ([`check_merge_in`])
/// reports no finding at all for a rebound import, whichever runner the
/// repository config names: not a break, and no advisory note either (see
/// [`check_parsed_strict`]). Jest's global `expect` lacks chai's `.to`, but
/// that fails loudly when the test runs, so it is no silent break.
#[test]
fn rebound_import_not_reported_by_check_merge() {
    struct Config(&'static str, &'static str);
    impl RepoFiles for Config {
        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            paths
                .iter()
                .map(|p| (p == self.0).then(|| self.1.to_string()))
                .collect()
        }
    }
    let base = "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n";
    let ours = "it('a', () => {\n  expect(1).toBe(1);\n});\n";
    let theirs = "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).to.equal(2);\n});\n";
    let merged = "it('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).to.equal(2);\n});\n";
    let configs = [
        Config("package.json", r#"{"devDependencies":{"jest":"^29.0.0"}}"#),
        Config(
            "jest.config.js",
            "module.exports = { testEnvironment: 'node' };\n",
        ),
        Config(
            "vitest.config.ts",
            "export default { test: { globals: true } };\n",
        ),
    ];
    for path in ["a.spec.ts", "a.test.js"] {
        let files = [FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        }];
        assert!(check_merge(&files).is_empty(), "{path}");
        for c in &configs {
            let found = check_merge_in(&files, c);
            assert!(found.is_empty(), "{path} with {}: {found:?}", c.0);
        }
    }
}

fn express_rival_cases() -> [String; 3] {
    let dir = crate::test_support::manifest_dir()
        .join("../../tests/fixtures/js_describe_rival_case_adds_conflict");
    ["base", "ours", "theirs"]
        .map(|v| std::fs::read_to_string(dir.join(format!("{v}.js"))).expect("Express fixture"))
}

#[test]
fn rival_test_adds_linked_to_a_cross_file_conflict() {
    use super::crossfile_conflicts::{RivalTests, RunLog};
    let [base, ours, theirs] = express_rival_cases();
    let fixture = [base.as_str(), ours.as_str(), theirs.as_str()];
    let path = "test/res.clearCookie.js";
    let entity = "res.clearCookie";
    let conflict = "lib/response.js";
    let code: &[(&str, &str)] = &[(conflict, entity)];
    let edits = [
        "context('cookies', () => {\ntest('café', () => clearCookie(0))\n})",
        "context('cookies', () => {\ntest('café', () => clearCookie(1))\n})",
        "context('cookies', () => {\ntest('café', () => clearCookie(2))\n})",
    ];
    for (name, file, conflicts, [base, ours, theirs], expected) in [
        (
            "express",
            path,
            code,
            fixture,
            Some((
                ".clearCookie(name, options)",
                "should set expires when passed",
                "should ignore maxAge",
            )),
        ),
        ("clean", path, &[][..], fixture, None),
        (
            "unrelated",
            path,
            &[("lib/router.js", "Router.handle")][..],
            fixture,
            None,
        ),
        ("same file", path, &[(path, entity)][..], fixture, None),
        ("one side", path, code, [&base, &ours, &base], None),
        ("identical", path, code, [&base, &ours, &ours], None),
        (
            "different blocks",
            path,
            code,
            [
                "",
                edits[1],
                "context('other', () => {\nit('other', () => clearCookie())\n})",
            ],
            None,
        ),
        (
            "one reference",
            path,
            code,
            [
                "",
                edits[1],
                "context('cookies', () => {\nit('other', () => noop())\n})",
            ],
            None,
        ),
        ("docs", "History.md", code, fixture, None),
        ("go", "x.go", code, fixture, None),
        (
            "changed",
            "x.ts",
            code,
            edits,
            Some(("cookies", "café", "café")),
        ),
        (
            "unterminated",
            "x.tsx",
            code,
            [
                "",
                edits[1],
                "context('cookies', () => {\nit('abc\nclearCookie()",
            ],
            None,
        ),
        ("empty", path, code, ["", "", ""], None),
    ] {
        let log = RunLog {
            conflicts: conflicts
                .iter()
                .map(|&(p, e)| (p.into(), e.into()))
                .collect(),
            ..Default::default()
        };
        let result = log.rival_tests(file, base, ours, theirs);
        assert_eq!(
            result,
            expected.map(|(block, ours, theirs)| RivalTests {
                block: block.into(),
                ours: ours.into(),
                theirs: theirs.into(),
                conflict: conflict.into(),
                entity: entity.into(),
            }),
            "{name}"
        );
        if let Some(pair) = result {
            let message = pair.message(file);
            for part in [file, &pair.ours, &pair.theirs, entity, conflict] {
                assert!(message.contains(part), "{name}: {message}");
            }
        }
    }
}

// ------------------------------- deleted members and uses of other things

/// The broken references of a merge in which one side deletes what the other
/// side's new code seems to use, as (path, symbol). Checked with the deleting
/// side as ours and as theirs, which must agree. `files`: (path, base,
/// deleting side, other side, merged).
fn member_breaks(files: &[(&str, &str, &str, &str, &str)]) -> Vec<(String, String)> {
    let run = |swap: bool| {
        let versions: Vec<FileVersions> = files
            .iter()
            .map(|&(path, base, deleting, adding, merged)| {
                let (ours, theirs) = if swap {
                    (adding, deleting)
                } else {
                    (deleting, adding)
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
        let side = if swap {
            MergeSide::Theirs
        } else {
            MergeSide::Ours
        };
        check_merge(&versions)
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .map(|f| {
                assert_eq!(f.side, Some(side), "{f}");
                (f.path.unwrap_or_default(), f.symbol)
            })
            .collect::<Vec<_>>()
    };
    let found = run(false);
    assert_eq!(found, run(true), "the side order changed the findings");
    found
}

/// One side deletes a member in `def.0` (`def.1` -> `def.2`), the other adds
/// `added` to `user.0`, which holds `user.1` before.
fn member_case(def: (&str, &str, &str), user: (&str, &str), added: &str) -> Vec<(String, String)> {
    let with = format!("{}{added}", user.1);
    member_breaks(&[
        (def.0, def.1, def.2, def.1, def.2),
        (user.0, user.1, user.1, &with, &with),
    ])
}

const LOGF_FIELD: (&str, &str, &str) = (
    "pkg/log/log.go",
    "package log\n\ntype Sink struct {\n\tName string\n\tLogf func(string)\n}\n",
    "package log\n\ntype Sink struct {\n\tName string\n}\n",
);
const LOGF_ONE_LINE: (&str, &str, &str) = (
    "pkg/log/log.go",
    "package log\n\ntype Sink struct{ Name string; Logf func(string) }\n",
    "package log\n\ntype Sink struct{ Name string }\n",
);
const ERRORF_METHOD: (&str, &str, &str) = (
    "receiver/double_test.go",
    "package receiver\n\ntype double struct{}\n\nfunc (d *double) Errorf(f string) {}\n",
    "package receiver\n\ntype double struct{}\n",
);
const SAVED_FIELD: (&str, &str, &str) = (
    "build/x.ts",
    "export class Cache {\n  saved = 0;\n  size = 1;\n}\n",
    "export class Cache {\n  size = 1;\n}\n",
);

#[test]
fn go_uses_of_other_things_are_no_uses_of_a_deleted_member() {
    let mut wrong = Vec::new();
    let head = "package app\n\nimport (\n\t\"fmt\"\n\tf2 \"fmt\"\n\t\"testing\"\n\t\"time\"\n)\n";
    for (name, def, added) in [
        (
            "kubernetes aad87f2ee976: t.Logf",
            LOGF_FIELD,
            "\nfunc TestA(t *testing.T) {\n\tt.Logf(\"x\")\n}\n",
        ),
        (
            "the same, one-line struct",
            LOGF_ONE_LINE,
            "\nfunc TestA(t *testing.T) {\n\tt.Logf(\"x\")\n}\n",
        ),
        (
            "opentelemetry ab8022a4ba6b: fmt.Errorf",
            ERRORF_METHOD,
            "\nfunc a() error {\n\treturn fmt.Errorf(\"x\")\n}\n",
        ),
        (
            "aliased import",
            ERRORF_METHOD,
            "\nfunc a() error {\n\treturn f2.Errorf(\"x\")\n}\n",
        ),
        (
            "captured in a closure",
            LOGF_FIELD,
            "\nfunc TestA(t *testing.T) {\n\tfunc() {\n\t\tt.Logf(\"x\")\n\t}()\n}\n",
        ),
        (
            "closure parameter over an unknown local",
            LOGF_FIELD,
            "\nfunc a() {\n\tt := b()\n\tt.Run(func(t *testing.T) {\n\t\tt.Logf(\"x\")\n\t})\n}\n",
        ),
        (
            "benchmark",
            LOGF_FIELD,
            "\nfunc BenchmarkA(b *testing.B) {\n\tb.Logf(\"x\")\n}\n",
        ),
        (
            "local variable with a foreign type",
            LOGF_FIELD,
            "\nfunc a() {\n\tvar t testing.T\n\tt.Logf(\"x\")\n}\n",
        ),
        (
            "a shadow that ended before the use",
            ERRORF_METHOD,
            "\nfunc a() error {\n\tif fmt := b(); fmt != nil {\n\t\tc()\n\t}\n\treturn fmt.Errorf(\"x\")\n}\n",
        ),
        (
            "a merge file in pkg/testing",
            (
                "pkg/testing/log.go",
                "package testing\n\ntype Sink struct {\n\tName string\n\tLogf func(string)\n}\n",
                "package testing\n\ntype Sink struct {\n\tName string\n}\n",
            ),
            "\nfunc TestA(t *testing.T) {\n\tt.Logf(\"x\")\n}\n",
        ),
        (
            "a qualified type of the member's name",
            (
                "pkg/log/log.go",
                "package log\n\ntype Sink struct {\n\tName string\n\tDuration int\n}\n",
                "package log\n\ntype Sink struct {\n\tName string\n}\n",
            ),
            "\nfunc a(d time.Duration) {}\n",
        ),
    ] {
        let found = member_case(def, ("app/a_test.go", head), added);
        if !found.is_empty() {
            wrong.push((name, found));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_removing_side_with_more_other_uses_hides_no_member_use_and_adds_none() {
    // The removing side has two `fmt.Errorf`, the merge one and a new
    // `d.Errorf`. The counts alone never reported this; the filter must not.
    let head = "package app\n\nimport \"fmt\"\n";
    let two = format!("{head}\nfunc a() {{\n\tfmt.Errorf(\"x\")\n\tfmt.Errorf(\"y\")\n}}\n");
    let one = format!("{head}\nfunc a() {{\n\tfmt.Errorf(\"x\")\n}}\n");
    let merged = format!("{one}\nfunc b(d *double) {{\n\td.Errorf(\"x\")\n}}\n");
    let (path, with, without) = ERRORF_METHOD;
    let found = member_breaks(&[
        (path, with, without, with, without),
        ("app/a.go", &two, &two, &merged, &merged),
    ]);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn go_uses_that_may_be_of_the_deleted_member_are_still_reported() {
    let head = "package app\n\nimport (\n\t\"fmt\"\n\n\t\"example.com/m/opts\"\n)\n";
    let field: (&str, &str, &str) = (
        "opts/opts.go",
        "package opts\n\ntype Opts struct {\n\tA int\n\tB int\n}\n",
        "package opts\n\ntype Opts struct {\n\tA int\n}\n",
    );
    let grouped: (&str, &str, &str) = (
        "opts/opts.go",
        "package opts\n\nconst (\n\tA = 1\n\tB = 2\n)\n\ntype T struct {\n\tC int\n\tB int\n}\n",
        "package opts\n\nconst (\n\tA = 1\n)\n\ntype T struct {\n\tC int\n}\n",
    );
    for (name, def, added, symbol) in [
        (
            "shadowed import",
            ERRORF_METHOD,
            "\nfunc a() {\n\tfmt := newDouble()\n\tfmt.Errorf(\"x\")\n}\n",
            "Errorf",
        ),
        (
            "import shadowed by a parameter",
            ERRORF_METHOD,
            "\nfunc a(fmt *double) {\n\tfmt.Errorf(\"x\")\n}\n",
            "Errorf",
        ),
        (
            "type of a package of the merge",
            field,
            "\nfunc a(o opts.Opts) int {\n\treturn o.B\n}\n",
            "B",
        ),
        (
            "unknown type",
            field,
            "\nfunc a() int {\n\to := c()\n\treturn o.B\n}\n",
            "B",
        ),
        (
            "unbound receiver",
            field,
            "\nfunc a() int {\n\treturn o.B\n}\n",
            "B",
        ),
        (
            "also a constant of a group",
            grouped,
            "\nfunc a() int {\n\treturn opts.B\n}\n",
            "B",
        ),
    ] {
        let found = member_case(def, ("app/a.go", head), added);
        let want = [("app/a.go".to_string(), symbol.to_string())];
        assert_eq!(found, want, "{name}");
    }
}

#[test]
fn a_go_import_path_is_matched_to_the_directories_of_the_merge() {
    let root: &[(&str, &str)] = &[("", "example.com/m")];
    let nested: &[(&str, &str)] = &[("", "example.com/m"), ("tools", "example.com/t")];
    for (path, dir, modules, want) in [
        ("testing", "pkg/testing", &[][..], false),
        ("testing", "pkg/testing", root, false),
        ("example.com/m/opts", "opts", &[], true),
        ("example.com/m/opts", "opts", root, true),
        ("example.com/other/opts", "opts", root, false),
        ("example.com/m", "", root, true),
        ("example.com/m", "", &[], true),
        ("testing", "", &[], false),
        ("example.com/t/gen", "tools/gen", nested, true),
        ("example.com/m/tools/gen", "tools/gen", nested, false),
        // A directory no known module holds.
        (
            "example.com/m/opts",
            "opts",
            &[("tools", "example.com/t")],
            true,
        ),
        ("k8s.io/api", "staging/src/k8s.io/api", root, true),
        ("github.com/a/b", "vendor/github.com/a/b", root, true),
    ] {
        assert_eq!(
            go_dir_may_be(path, dir, modules),
            want,
            "{path} in {dir:?} with {modules:?}"
        );
    }
}

#[test]
fn ecma_locals_are_no_uses_of_a_deleted_member() {
    let mut wrong = Vec::new();
    for (name, added) in [
        (
            "vscode 7d32bacb9788: a local",
            "export function f() {\n  const saved = g();\n  use(saved);\n}\n",
        ),
        ("parameter", "export function f(saved) {\n  use(saved);\n}\n"),
        ("lone arrow parameter", "export const f = saved => use(saved);\n"),
        (
            "catch variable",
            "export function f() {\n  try {\n    g();\n  } catch (saved) {\n    use(saved);\n  }\n}\n",
        ),
        (
            "loop variable",
            "export function f(xs) {\n  for (const saved of xs) {\n    use(saved);\n  }\n}\n",
        ),
        (
            "import",
            "import { saved } from './state';\nexport function f() {\n  use(saved);\n}\n",
        ),
        (
            "shorthand",
            "export function f() {\n  const saved = g();\n  use({ saved });\n}\n",
        ),
        (
            "renaming and array patterns",
            "export function f(x) {\n  const { a: [saved = 1] } = x;\n  use(saved);\n}\n",
        ),
        (
            "nested function",
            "export function f() {\n  function saved() {}\n  use(saved);\n}\n",
        ),
    ] {
        for path in ["src/a.ts", "src/a.tsx", "src/a.js"] {
            let found = member_case(SAVED_FIELD, (path, "export const z = 1;\n"), added);
            if !found.is_empty() {
                wrong.push((name, path, found));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn ecma_uses_that_may_be_of_the_deleted_member_are_still_reported() {
    let pair: (&str, &str, &str) = (
        "build/x.ts",
        "export const a = 1, saved = 2;\n\nexport class Cache {\n  saved = 0;\n  size = 1;\n}\n",
        "export const a = 1;\n\nexport class Cache {\n  size = 1;\n}\n",
    );
    let function: (&str, &str, &str) = (
        "build/x.ts",
        "export function saved() {}\n\nexport class Cache {\n  saved = 0;\n  size = 1;\n}\n",
        "export class Cache {\n  size = 1;\n}\n",
    );
    for (name, def, added) in [
        (
            "this.saved beside a local",
            SAVED_FIELD,
            "export function f() {\n  const saved = this.saved;\n  use(saved);\n}\n",
        ),
        (
            "destructured from an object",
            SAVED_FIELD,
            "export function f() {\n  const { saved } = this;\n  use(saved);\n}\n",
        ),
        (
            "no binding in the file",
            SAVED_FIELD,
            "export function f() {\n  use(saved);\n}\n",
        ),
        (
            "also a function",
            function,
            "import { saved } from '../build/x';\nexport const f = () => use(saved);\n",
        ),
        (
            "also the second constant of a declaration",
            pair,
            "import { saved } from '../build/x';\nexport const f = () => use(saved);\n",
        ),
    ] {
        let found = member_case(def, ("src/a.ts", "export const z = 1;\n"), added);
        let want = [("src/a.ts".to_string(), "saved".to_string())];
        assert_eq!(found, want, "{name}");
    }
}

#[test]
fn member_filter_survives_broken_and_deep_input() {
    let go = "package app\n\nimport \"fmt\"\n";
    let deep_go = format!(
        "\nfunc a() {{\n\tx := {}fmt.Errorf(\"x\"){}\n}}\n",
        "(".repeat(3000),
        ")".repeat(3000)
    );
    let deep_ts = format!(
        "const saved = {}saved{};\n",
        "[".repeat(3000),
        "]".repeat(3000)
    );
    for added in [
        deep_go.as_str(),
        "\nfunc ( {\n\tfmt := fmt.Errorf(\n",
        "\nfunc a(é",
    ] {
        let _ = member_case(ERRORF_METHOD, ("app/a.go", go), added);
    }
    for added in [
        deep_ts.as_str(),
        "const { saved = } = (saved =>\n",
        "é saved(",
    ] {
        let _ = member_case(SAVED_FIELD, ("src/a.ts", "let z = 1;\n"), added);
    }
}

// --------------------------------- YAML that mentions a deleted name

/// The breaks of a merge where one side deletes Go's `NewFoo` and the other
/// adds a call of it, with `extra` files (path, text) the adding side added.
fn deleted_go_function(extra: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut files = vec![
        (
            "a.go",
            "package p\n\nfunc NewFoo() int { return 1 }\n",
            "package p\n",
            "package p\n\nfunc NewFoo() int { return 1 }\n",
            "package p\n",
        ),
        (
            "b.go",
            "package p\n\nfunc Main() int { return 0 }\n",
            "package p\n\nfunc Main() int { return 0 }\n",
            "package p\n\nfunc Main() int { return NewFoo() }\n",
            "package p\n\nfunc Main() int { return NewFoo() }\n",
        ),
    ];
    files.extend(extra.iter().map(|&(path, text)| (path, "", "", text, text)));
    member_breaks(&files)
}

fn broken_new_foo() -> Vec<(String, String)> {
    vec![("b.go".to_string(), "NewFoo".to_string())]
}

/// The shape of an opentelemetry-collector-contrib `.chloggen` entry.
const CHANGELOG: &str = "\
# One of 'breaking', 'deprecation', 'new_component', 'enhancement', 'bug_fix'
change_type: breaking

component: pkg/ottl

# Surround your text with quotes (\"\") if it needs to start with a backtick.
note: \"Rename NewFoo to NewBar\"

issues: [43315]

subtext: |
  NewFoo
  NewFoo: gone
  - Call NewBar instead of NewFoo.

change_logs: [api]
";

#[test]
fn yaml_prose_does_not_hide_a_broken_reference() {
    assert_eq!(deleted_go_function(&[]), broken_new_foo());
    for yaml in [
        CHANGELOG,
        "note: \"Rename NewFoo to NewBar\"\n",
        "note: \"Rename \\\"NewFoo\\\" to NewBar\"\n",
        "note: Remove NewFoo from ottl\n",
        "note: Remove `NewFoo`\n",
        "# NewFoo\nnote: x # NewFoo\n",
        "subtext: |\n  NewFoo\n\n  NewFoo: gone\n  # NewFoo\nend: x\n",
        "- note: >-\n    NewFoo\n    is gone\n- note: x\n",
        "- |\n  NewFoo\n",
    ] {
        for path in [".chloggen/x.yaml", "x.yml", "X.YAML"] {
            let found = deleted_go_function(&[(path, yaml)]);
            assert_eq!(found, broken_new_foo(), "{path}: {yaml}");
        }
    }
}

#[test]
fn prose_files_still_do_not_hide_a_broken_reference() {
    for path in ["a.md", "a.markdown", "a.rst", "a.txt", "a.adoc"] {
        let found = deleted_go_function(&[(path, "NewFoo\n")]);
        assert_eq!(found, broken_new_foo(), "{path}");
    }
}

#[test]
fn yaml_that_may_name_generated_code_keeps_the_check_silent() {
    for yaml in [
        "components:\n  schemas:\n    NewFoo:\n      type: object\n",
        "get:\n  operationId: NewFoo\n",
        "- name: \"NewFoo\" # x\n",
        "- NewFoo\n",
        "names: [A, NewFoo]\n",
        "names: {NewFoo: 1}\n",
        "names: [\n  A, # a\n  NewFoo # last\n]\n",
        "names: {\n  a: 1, NewFoo: 2,\n}\n",
        "  NewFoo,\n",
        "text: |\n  prose\nNewFoo: 1\n",
        "- text: |\n    prose\n  NewFoo: 1\n",
    ] {
        for path in ["api.yaml", "api.yml"] {
            assert_eq!(deleted_go_function(&[(path, yaml)]), [], "{path}: {yaml}");
        }
    }
}

#[test]
fn yaml_prose_adds_no_finding_of_its_own() {
    let log = ("x.yaml", CHANGELOG);
    // Another file of the merge defines the name, or may define it.
    let go = ("c.go", "package p\n\nfunc NewFoo() int { return 2 }\n");
    assert_eq!(deleted_go_function(&[log, go]), []);
    let c = ("gen/foo.c", "int NewFoo(void) { return 1; }\n");
    assert_eq!(deleted_go_function(&[log, c]), []);
    // Nothing calls the deleted function.
    let with = "package p\n\nfunc NewFoo() int { return 1 }\n";
    let found = member_breaks(&[
        ("a.go", with, "package p\n", with, "package p\n"),
        (log.0, "", log.1, "", log.1),
    ]);
    assert_eq!(found, []);
}

#[test]
fn yaml_prose_is_no_definition_in_any_language() {
    // (defining file, its text, what is left, using file, before, after)
    for (def, with, without, user, before, after) in [
        (
            "src/a.ts",
            "export function newFoo() {\n  return 1;\n}\nexport const z = 1;\n",
            "export const z = 1;\n",
            "src/b.ts",
            "export const y = 1;\n",
            "import { newFoo } from './a';\nexport const y = newFoo();\n",
        ),
        (
            "src/a.js",
            "export function newFoo() {\n  return 1;\n}\nexport const z = 1;\n",
            "export const z = 1;\n",
            "src/b.js",
            "export const y = 1;\n",
            "import { newFoo } from './a.js';\nexport const y = newFoo();\n",
        ),
        (
            "pkg/a.py",
            "def newFoo():\n    return 1\n\n\nZ = 1\n",
            "Z = 1\n",
            "pkg/b.py",
            "Y = 1\n",
            "from pkg.a import newFoo\n\nY = newFoo()\n",
        ),
        (
            "src/a.rs",
            "pub fn newFoo() -> u8 {\n    1\n}\n\npub const Z: u8 = 1;\n",
            "pub const Z: u8 = 1;\n",
            "src/b.rs",
            "pub fn y() -> u8 {\n    1\n}\n",
            "pub fn y() -> u8 {\n    crate::a::newFoo()\n}\n",
        ),
        (
            "p/A.java",
            "package p;\n\nclass A {\n  static int newFoo() { return 1; }\n  static int z() { return 1; }\n}\n",
            "package p;\n\nclass A {\n  static int z() { return 1; }\n}\n",
            "p/B.java",
            "package p;\n\nclass B {\n  int y() { return 1; }\n}\n",
            "package p;\n\nclass B {\n  int y() { return A.newFoo(); }\n}\n",
        ),
    ] {
        let breaks = |yaml: &str| {
            member_breaks(&[
                (def, with, without, with, without),
                (user, before, before, after, after),
                ("x.yaml", "", yaml, "", yaml),
            ])
        };
        let want = [(user.to_string(), "newFoo".to_string())];
        assert_eq!(breaks("note: Remove newFoo from a\n"), want, "{user}");
        assert_eq!(breaks("operationId: newFoo\n"), [], "{user}");
    }
}

#[test]
fn yaml_names_are_whole_keys_and_scalars() {
    for (yaml, want) in [
        (
            CHANGELOG,
            "change_type breaking component note issues 43315 subtext change_logs api",
        ),
        ("a: b\r\nc: d # e\r\n", "a b c d"),
        ("\u{feff}a: |\r\n  b\r\nc:\r\n", "a c"),
        ("\"a\": 'b'\n'c d': \"e\"\n", "a b e"),
        ("\"a\\\"b\": c\n'it''s': d\n", "c d"),
        ("a: &x !t b\n&y c: !u\n", "a b c"),
        ("- - a\n- ? b\n  : c\n", "a b c"),
        ("a: [b, 'c', {d: \"e\"}]\n", "a b c d e"),
        (
            "a: {\n  b: 1, c: d,\n  # e\n  f\n}\ng: h i\n",
            "a b 1 c d f g",
        ),
        ("a: http://b\nc: d: e\n", "a c"),
        ("a # b: c\n", "a"),
        ("a: >2- # b\n   c\n d: |\n  e\n", "a"),
        ("- |\n b\n- c\n", "c"),
        ("a: | b\n  c\n", "a c"),
        ("|\n  a\n", "a"),
        ("a:\n\t b: c\n", "a b c"),
        // Malformed or odd input must not panic.
        ("", ""),
        ("\"", ""),
        ("'", ""),
        ("\"\\", ""),
        ("\"a", "a"),
        (":", ""),
        ("-", ""),
        ("- ?", ""),
        ("&", ""),
        ("!é", ""),
        ("[", ""),
        ("]}", ""),
        ("#", ""),
        ("é: \"ü\"\n\u{a0}ß: 名前 # ø\n", "é ü ß 名前"),
        ("\"é\\é\": 'é''é'\n", ""),
    ] {
        let names = yaml_names(yaml);
        let names: Vec<&str> = names.lines().collect();
        assert_eq!(names.join(" "), want, "{yaml:?}");
    }
}
