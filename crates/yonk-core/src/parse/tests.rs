use super::*;
use std::collections::HashSet;
use EntityKind::{Class, Constant, Function, Import, Interstitial as Gap, Method, Statement, Type};

const TS: &str = include_str!("fixtures/sample.ts");
const JS: &str = include_str!("fixtures/sample.js");
const PY: &str = include_str!("fixtures/sample.py");
const GO: &str = include_str!("fixtures/sample.go");

/// Parse and check the tiling invariants every result must hold: spans are
/// contiguous, cover the file, concatenate back to the source, and every
/// `(kind, name)` key is unique.
fn parse_ok(lang: Language, src: &str) -> Vec<Entity> {
    let entities = parse_entities(lang, src).unwrap_or_else(|e| panic!("{lang:?}: {e}"));
    let mut pos = 0;
    let mut rebuilt = String::with_capacity(src.len());
    let mut keys = HashSet::new();
    for e in &entities {
        assert_eq!(e.span.start, pos, "{lang:?}: gap or overlap at {e:?}");
        assert!(e.span.end > e.span.start, "{lang:?}: empty entity {e:?}");
        rebuilt.push_str(&src[e.span.clone()]);
        pos = e.span.end;
        assert!(
            keys.insert(e.key()),
            "{lang:?}: duplicate key {:?}",
            e.key()
        );
    }
    assert_eq!(pos, src.len(), "{lang:?}: entities don't reach the end");
    assert_eq!(rebuilt, src, "{lang:?}: round trip differs");
    entities
}

fn kinds_and_names(lang: Language, src: &str) -> Vec<(EntityKind, String)> {
    parse_ok(lang, src)
        .into_iter()
        .map(|e| (e.kind, e.name))
        .collect()
}

fn expect(lang: Language, src: &str, expected: &[(EntityKind, &str)]) {
    let got = kinds_and_names(lang, src);
    let want: Vec<(EntityKind, String)> =
        expected.iter().map(|(k, n)| (*k, n.to_string())).collect();
    assert_eq!(got, want, "{lang:?}");
}

/// The text of the entity with key `(kind, name)`.
fn span_text<'a>(lang: Language, src: &'a str, kind: EntityKind, name: &str) -> &'a str {
    let e = parse_ok(lang, src)
        .into_iter()
        .find(|e| e.kind == kind && e.name == name)
        .unwrap_or_else(|| panic!("no {kind:?} {name}"));
    &src[e.span]
}

#[test]
fn round_trip_every_language() {
    let cases: &[(Language, &str)] = &[
        (Language::TypeScript, TS),
        (Language::JavaScript, JS),
        (Language::Python, PY),
        (Language::Go, GO),
        // Edge cases: empty, no trailing newline, CRLF, comments only,
        // trailing whitespace without a newline.
        (Language::TypeScript, ""),
        (Language::Python, ""),
        (Language::Go, "package p\n\nfunc F() {}"),
        (
            Language::JavaScript,
            "function f() {}\r\n\r\nfunction g() {}\r\n",
        ),
        (Language::Python, "# only\n# comments\n"),
        (Language::Python, "def f():\n    pass\n   "),
        (Language::TypeScript, "const a = 1; function f() {}\n"),
    ];
    for (lang, src) in cases {
        parse_ok(*lang, src);
    }
}

#[test]
fn typescript_fixture_entities() {
    expect(
        Language::TypeScript,
        TS,
        &[
            (Gap, "^|import"),
            (Import, "import"),
            (Gap, "import|ANSWER"),
            (Constant, "ANSWER"),
            (Gap, "ANSWER|add"),
            (Function, "add"),
            (Gap, "add|Shape"),
            (Class, "Shape"),
            (Method, "Shape.area"),
            (Gap, "Shape.area|Id"),
            (Type, "Id"),
            (Gap, "Id|Color"),
            (Type, "Color"),
            (Gap, "Color|overload"),
            (Function, "overload"),
            (Function, "overload#2"),
            (Function, "overload#3"),
            (Gap, "overload|Circle"),
            (Class, "Circle"),
            (Method, "Circle.radius"),
            (Gap, "Circle.radius|Circle.constructor"),
            (Method, "Circle.constructor"),
            (Gap, "Circle.constructor|Circle.area"),
            (Method, "Circle.area"),
            (Gap, "Circle.area|Circle.get diameter"),
            (Method, "Circle.get diameter"),
            (Gap, "Circle.get diameter|Circle.set diameter"),
            (Method, "Circle.set diameter"),
            (Gap, "Circle.set diameter|Circle.unit"),
            (Method, "Circle.unit"),
            (Gap, "Circle.unit|Geometry"),
            (Type, "Geometry"),
            (Gap, "Geometry|main"),
            (Function, "main"),
        ],
    );
}

#[test]
fn javascript_fixture_entities() {
    expect(
        Language::JavaScript,
        JS,
        &[
            (Gap, "^|fs"),
            (Constant, "fs"),
            (Import, "import"),
            (Gap, "import|loadConfig"),
            (Function, "loadConfig"),
            (Gap, "loadConfig|ids"),
            (Function, "ids"),
            (Gap, "ids|counter"),
            (Constant, "counter"),
            (Gap, "counter|Store"),
            (Class, "Store"),
            (Method, "Store.#items"),
            (Gap, "Store.#items|Store.add"),
            (Method, "Store.add"),
            (Gap, "Store.add|Store.get size"),
            (Method, "Store.get size"),
            (Gap, "Store.get size|render"),
            (Function, "render"),
            (Gap, "render|module.exports ="),
            (Statement, "module.exports ="),
        ],
    );
}

#[test]
fn python_fixture_entities() {
    expect(
        Language::Python,
        PY,
        &[
            (Gap, "^|import"),
            (Import, "import"),
            (Gap, "import|MAX_SIZE"),
            (Constant, "MAX_SIZE"),
            (Constant, "timeout"),
            (Gap, "timeout|Pair"),
            (Type, "Pair"),
            (Gap, "Pair|helper"),
            (Function, "helper"),
            (Gap, "helper|Point"),
            (Class, "Point"),
            (Method, "Point.x"),
            (Method, "Point.y"),
            (Gap, "Point.y|Point.norm"),
            (Method, "Point.norm"),
            (Gap, "Point.norm|Point.origin"),
            (Method, "Point.origin"),
            (Gap, "Point.origin|Point.total"),
            (Method, "Point.total"),
            (Gap, "Point.total|Empty"),
            (Class, "Empty"),
            (Gap, "Empty|main"),
            (Function, "main"),
            (Gap, "main|if __name__ == \"__main__\""),
            (Statement, "if __name__ == \"__main__\""),
        ],
    );
}

#[test]
fn go_fixture_entities() {
    expect(
        Language::Go,
        GO,
        &[
            (Gap, "^|import"),
            (Import, "import"),
            (Gap, "import|MaxSize"),
            (Constant, "MaxSize"),
            (Gap, "MaxSize|A"),
            (Constant, "A"),
            (Gap, "A|verbose"),
            (Constant, "verbose"),
            (Gap, "verbose|Server"),
            (Type, "Server"),
            (Type, "Server.name"),
            (Type, "Server }"),
            (Gap, "Server }|type ("),
            (Type, "type ("),
            (Type, "ID"),
            (Type, "Alias"),
            (Type, "type )"),
            (Gap, "type )|NewServer"),
            (Function, "NewServer"),
            (Gap, "NewServer|Server.Name"),
            (Method, "Server.Name"),
            (Gap, "Server.Name|Server.String"),
            (Method, "Server.String"),
            (Gap, "Server.String|Box"),
            (Type, "Box"),
            (Gap, "Box|Box.Get"),
            (Method, "Box.Get"),
            (Gap, "Box.Get|init"),
            (Function, "init"),
        ],
    );
}

#[test]
fn doc_comments_and_decorators_belong_to_their_entity() {
    let cases: &[(Language, &str, EntityKind, &str, &str)] = &[
        (
            Language::TypeScript,
            TS,
            Constant,
            "ANSWER",
            "/** The answer. */\n",
        ),
        (Language::TypeScript, TS, Class, "Circle", "@sealed\n"),
        (
            Language::TypeScript,
            TS,
            Method,
            "Circle.area",
            "  /** Area",
        ),
        (Language::TypeScript, TS, Method, "Circle.unit", "  @memo\n"),
        (
            Language::JavaScript,
            JS,
            Function,
            "loadConfig",
            "// Reads the config.\n",
        ),
        (
            Language::Python,
            PY,
            Function,
            "helper",
            "# Helper for paths.\n",
        ),
        (Language::Python, PY, Class, "Point", "@dataclass\n"),
        (
            Language::Python,
            PY,
            Method,
            "Point.origin",
            "    # Mirror image.\n    @staticmethod\n",
        ),
        (Language::Go, GO, Type, "Server", "// Server serves.\n"),
        (
            Language::Go,
            GO,
            Method,
            "Server.Name",
            "// Name returns the name.\n",
        ),
    ];
    for (lang, src, kind, name, prefix) in cases {
        let text = span_text(*lang, src, *kind, name);
        assert!(
            text.starts_with(prefix),
            "{lang:?} {name}: {text:?} should start with {prefix:?}"
        );
    }
}

#[test]
fn comments_separated_by_a_blank_line_stay_interstitial() {
    let src = "// header\n\nfunction f() {}\n";
    expect(Language::JavaScript, src, &[(Gap, "^|f"), (Function, "f")]);
    // A comment trailing code on its line is not a doc comment for the next.
    let src = "const a = 1; // note\nfunction f() {}\n";
    assert_eq!(
        span_text(Language::TypeScript, src, Function, "f"),
        "function f() {}\n"
    );
}

#[test]
fn class_header_runs_to_the_first_member() {
    let header = span_text(Language::TypeScript, TS, Class, "Circle");
    assert_eq!(header, "@sealed\nexport class Circle implements Shape {\n");
    // A field owns its terminating `;` and the rest of its line.
    let field = span_text(Language::TypeScript, TS, Method, "Circle.radius");
    assert_eq!(field, "  radius = 1;\n");
    // A Python class docstring stays in the header.
    let header = span_text(Language::Python, PY, Class, "Point");
    assert!(header.ends_with("\"\"\"A point.\"\"\"\n\n"), "{header:?}");
    // The closing brace is an interstitial, not part of the last method.
    let last = span_text(Language::TypeScript, TS, Method, "Circle.unit");
    assert!(last.ends_with("return new Circle(1);\n  }\n"), "{last:?}");
}

#[test]
fn tsx_falls_back_to_the_tsx_grammar() {
    let src = "export function App() {\n  return <div>hi</div>;\n}\n";
    expect(Language::TypeScript, src, &[(Function, "App")]);
    // Plain TypeScript type assertions still parse with the TS grammar.
    let src = "const n = <number>value;\n";
    expect(Language::TypeScript, src, &[(Constant, "n")]);
}

#[test]
fn syntax_errors_are_reported() {
    let cases: &[(Language, &str)] = &[
        (Language::TypeScript, "function f( {\n"),
        (Language::JavaScript, "class {\n"),
        (Language::Python, "def f(:\n    pass\n"),
        (Language::Go, "package p\nfunc F( {\n"),
    ];
    for (lang, src) in cases {
        match parse_entities(*lang, src) {
            Err(ParseError::Syntax { lang: l, .. }) => assert_eq!(l, *lang),
            other => panic!("{lang:?}: expected a syntax error, got {other:?}"),
        }
    }
}

/// tree-sitter-python takes a suite without a statement as an empty block
/// and reports no error; Python rejects it, so the merge must be told.
#[test]
fn python_suites_without_a_body_are_missed_errors() {
    let missed = |src: &str| {
        let p = parse_with_tree(Language::Python, src).unwrap();
        missed_error(Language::Python, [&p, &p, &p])
    };
    let bad = [
        "def f():\nx = 1\n",
        "x = 1\n\n\ndef f():",
        "def f():\n    # todo\n",
        "async def f():\ndef g():\n    pass\n",
        "@d\ndef f():\nx = 1\n",
        "class A:\n\n\nx = 1\n",
        "class A:\n    def f(self):\n\n    x = 1\n",
        "def f():\n    def g():\n    return g\n",
        "if x:\nelse:\n    y()\n",
        "if x:\n    y()\nelif z:\nelse:\n    y()\n",
        "if x:\n    y()\nelse:\n",
        "for a in b:\nx = 1\n",
        "while a:\nx = 1\n",
        "with a:\nx = 1\n",
        "try:\nexcept E:\n    pass\n",
        "try:\n    pass\nexcept E:\nx = 1\n",
        "try:\n    pass\nexcept* E:\nx = 1\n",
        "try:\n    pass\nfinally:\n",
        "match x:\n    case 1:\n    case 2:\n        pass\n",
        "match x:\ny = 1\n",
    ];
    for src in bad {
        assert!(missed(src), "{src:?}");
    }
    let good = [
        "",
        "def f(): pass\n",
        "def f(): ...",
        "def f():\n    \"\"\"Doc.\"\"\"\n",
        "def f():  # a\n\n    # b\n    pass\n",
        "def f():\n    \\\n    pass\n",
        "class A: x = 1; y = 2\n",
        "if x: pass\nelse: pass\n",
        "try:\n    pass\nexcept (A, B) as e:\n    pass\nelse:\n    pass\nfinally:\n    pass\n",
        "match x:\n    case [a, *_] if a:\n        pass\n    case _: pass\n",
        "f = lambda: 0\nd = {1: 2}\ns = x[1:]\n",
    ];
    for src in good {
        assert!(!missed(src), "{src:?}");
    }
}

/// Nor does it report lines of one suite at different columns.
#[test]
fn python_suites_that_do_not_line_up_are_missed_errors() {
    let missed = |src: &str| {
        let p = parse_with_tree(Language::Python, src).unwrap();
        missed_error(Language::Python, [&p, &p, &p])
    };
    let bad = [
        "class A:\n    def f(self):\n            x()\n        y()\n",
        "class A:\n    def f(self):\n            x()\n        y()\n\n    def g(self):\n        pass\n",
        "def f():\n    x()\n        y()\n",
        "def f():\n    if a:\n        x()\n      y()\n",
        "x = 1\n    y = 2\n",
        "    return 0\n\n\ndef f():\n    pass\n",
    ];
    for src in bad {
        assert!(missed(src), "{src:?}");
    }
    let good = [
        "def f():\n  x()\n\n\ndef g():\n        x()\n        y()\n",
        "def f():\n    x(); y()\n    z()\n",
        "if a: x(); y()\nz()\n",
        "def f():\n    x(\n1)\n    y = \"\"\"\na\n\"\"\"; z()\n    w()\n",
        "def f():\n        # deep\n    x()\n  # shallow\n    y()\n# none\n",
        "def f():\n\tx()\n\ty()\n",
        "def f():\n    @d\n    def g():\n        pass\n\n    return g\n",
        "\u{feff}import a\nimport b\n",
        "class A:\r\n    x = 1\r\n\r\n    def f(self):\r\n        pass\r\n",
    ];
    for src in good {
        assert!(!missed(src), "{src:?}");
    }
}

#[test]
fn go_receivers_strip_pointers_and_type_parameters() {
    let src = "package p\n\nfunc (s *S) A() {}\nfunc (S) B() {}\nfunc (m *Map[K, V]) C() {}\n";
    expect(
        Language::Go,
        src,
        &[
            (Gap, "^|S.A"),
            (Method, "S.A"),
            (Method, "S.B"),
            (Method, "Map.C"),
        ],
    );
}

/// A synthetic TypeScript file of about `lines` lines.
fn big_typescript(lines: usize) -> String {
    let mut src = String::from("import { x } from \"./x\";\n\n");
    let mut i = 0;
    while src.lines().count() < lines {
        src.push_str(&format!(
            "/** Doc {i}. */\nexport function f{i}(a: number, b: string): string {{\n  const s = `${{a}}-${{b}}`;\n  if (a > {i}) {{\n    return s.toUpperCase();\n  }}\n  return s;\n}}\n\nclass C{i} {{\n  m(): number {{\n    return {i};\n  }}\n}}\n\n"
        ));
        i += 1;
    }
    src
}

#[test]
fn parses_a_large_file() {
    let src = big_typescript(5_000);
    let entities = parse_ok(Language::TypeScript, &src);
    assert!(entities.len() > 1_000);
}

/// Acceptance: a 5,000-line file parses in under 20 ms in release mode.
/// Run with `cargo test --release -p yonk-core -- --ignored parse_speed`.
#[test]
#[ignore = "timing; run in release mode"]
fn parse_speed_5000_lines_under_20ms() {
    let src = big_typescript(5_000);
    parse_entities(Language::TypeScript, &src).expect("parses"); // warm up
    let best = (0..5)
        .map(|_| {
            let t = std::time::Instant::now();
            parse_entities(Language::TypeScript, &src).expect("parses");
            t.elapsed()
        })
        .min()
        .expect("five runs");
    eprintln!("5,000-line TypeScript file: {best:?}");
    if !cfg!(debug_assertions) {
        assert!(best.as_millis() < 20, "took {best:?}");
    }
}

thread_local! {
    /// Grammars handed to `with_tree` on this thread, in order.
    static ATTEMPTS: std::cell::RefCell<Vec<tree_sitter::Language>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Called by `with_tree` in test builds so tests can see which grammars ran.
pub(super) fn record_attempt(grammar: &tree_sitter::Language) {
    ATTEMPTS.with(|a| a.borrow_mut().push(grammar.clone()));
}

/// Parse `src` as `lang` and return the grammars tried along the way.
fn grammars_tried(lang: Language, src: &str) -> Vec<tree_sitter::Language> {
    ATTEMPTS.with(|a| a.borrow_mut().clear());
    let _ = parse_entities(lang, src);
    ATTEMPTS.with(|a| a.borrow_mut().drain(..).collect())
}

#[test]
fn tsx_paths_use_only_the_tsx_grammar() {
    let ts: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
    let tsx: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TSX.into();
    let js: tree_sitter::Language = tree_sitter_javascript::LANGUAGE.into();
    let jsx_src = "import React from 'react';\n\nexport function App() {\n  return <div className=\"x\">hi</div>;\n}\n\nconst Item = () => <li>one</li>;\n";
    let ts_src =
        "const n = <number>value;\n\nexport function f(x: number): number {\n  return x;\n}\n";
    let js_src = "function f() {\n  return 1;\n}\n";
    // (path, source, grammars that must be tried, in order)
    let cases: Vec<(&str, &str, Vec<&tree_sitter::Language>)> = vec![
        ("src/App.tsx", jsx_src, vec![&tsx]),
        ("src/App.TSX", jsx_src, vec![&tsx]),
        ("src/util.ts", ts_src, vec![&ts]),
        ("src/util.mts", ts_src, vec![&ts]),
        ("src/a.js", js_src, vec![&js]),
        ("src/a.jsx", jsx_src, vec![&js]),
    ];
    for (path, src, want) in cases {
        let lang = Language::from_path(std::path::Path::new(path)).expect(path);
        let entities = parse_ok(lang, src);
        assert!(
            entities.iter().any(|e| e.kind != Gap),
            "{path}: no named entities in {entities:?}"
        );
        let tried = grammars_tried(lang, src);
        let want: Vec<tree_sitter::Language> = want.into_iter().cloned().collect();
        assert_eq!(tried, want, "{path}: wrong grammars tried");
    }
}

#[test]
fn tsx_entities_match_the_typescript_fallback() {
    // A `.tsx` file yields the same entities as the old TS-then-TSX path.
    let src = "export function App() {\n  return <div>hi</div>;\n}\n\nclass Box {\n  render() {\n    return <span />;\n  }\n}\n";
    let direct = parse_ok(Language::Tsx, src);
    let fallback = parse_ok(Language::TypeScript, src);
    assert_eq!(direct, fallback);
    let named: Vec<(EntityKind, &str)> = direct
        .iter()
        .filter(|e| e.kind != Gap)
        .map(|e| (e.kind, e.name.as_str()))
        .collect();
    assert_eq!(
        named,
        [(Function, "App"), (Class, "Box"), (Method, "Box.render")]
    );
}

#[test]
fn tsx_rejects_typescript_type_assertions() {
    // `<T>x` is not valid in `.tsx`; with no TS retry the caller falls back
    // to a line merge instead of guessing.
    let src = "const n = <number>value;\n";
    assert!(matches!(
        parse_entities(Language::Tsx, src),
        Err(ParseError::Syntax {
            lang: Language::Tsx,
            ..
        })
    ));
}

/// Every sample, including a syntax error and a TS file that needs the TSX
/// retry, so a reused parser must recover from failed parses.
fn reuse_cases() -> Vec<(Language, &'static str)> {
    vec![
        (Language::TypeScript, TS),
        (Language::JavaScript, JS),
        (Language::Python, PY),
        (Language::Go, GO),
        (Language::TypeScript, "const el = <div>{x}</div>;\n"),
        (Language::Tsx, "export const A = () => <b/>;\n"),
        (Language::Python, "def f(:\n"),
        (Language::Go, "package p\nfunc F( {\n"),
    ]
}

fn reference_results() -> Vec<Result<Vec<Entity>, ParseError>> {
    reuse_cases()
        .into_iter()
        .map(|(l, s)| parse_entities(l, s))
        .collect()
}

#[test]
fn reused_parsers_give_the_same_results_in_a_loop() {
    let want = reference_results();
    assert!(want[..6].iter().all(Result::is_ok));
    assert!(want[6..]
        .iter()
        .all(|r| matches!(r, Err(ParseError::Syntax { .. }))));
    let before = PARSERS_CREATED.with(|n| n.get());
    for _ in 0..50 {
        for ((lang, src), expected) in reuse_cases().into_iter().zip(&want) {
            assert_eq!(&parse_entities(lang, src), expected, "{lang:?}");
        }
    }
    // Every grammar was already cached by the reference pass.
    assert_eq!(PARSERS_CREATED.with(|n| n.get()), before);
}

#[test]
fn reused_parsers_give_the_same_results_on_many_threads() {
    let want = reference_results();
    let handles: Vec<_> = (0..8)
        .map(|t| {
            let want = want.clone();
            std::thread::spawn(move || {
                let cases = reuse_cases();
                for i in 0..40 {
                    // Vary the order per thread so grammars interleave.
                    let k = (i + t) % cases.len();
                    let (lang, src) = cases[k];
                    assert_eq!(parse_entities(lang, src), want[k], "{lang:?}");
                }
                PARSERS_CREATED.with(|n| n.get())
            })
        })
        .collect();
    for h in handles {
        let created = h.join().expect("parse thread panicked");
        // At most one parser per grammar per thread.
        assert!(created <= Grammar::COUNT, "created {created} parsers");
    }
}

const PY_MEMBERS: &str = include_str!("fixtures/members.py");
const TS_MEMBERS: &str = include_str!("fixtures/members.ts");
const JS_MEMBERS: &str = include_str!("fixtures/members.js");

#[test]
fn python_class_attributes_and_nested_classes_are_members() {
    expect(
        Language::Python,
        PY_MEMBERS,
        &[
            (Class, "Config"),
            (Method, "Config.__slots__"),
            (Method, "Config.name"),
            (Method, "Config.debug"),
            (Method, "Config.retries"),
            // Tuple targets aren't one name: they stay in the gap.
            (Gap, "Config.retries|Config.Meta"),
            // A nested class is split too: a header and its own members.
            (Method, "Config.Meta"),
            (Method, "Config.Meta.ordering"),
            (Gap, "Config.Meta.ordering|Config.Meta.label"),
            (Method, "Config.Meta.label"),
            (Gap, "Config.Meta.label|Config.load"),
            (Method, "Config.load"),
            (Gap, "Config.load|Config.Entry"),
            (Method, "Config.Entry"),
            (Method, "Config.Entry.key"),
            // Statements other than plain assignments stay in the gap.
            (Gap, "Config.Entry.key|Config.LIMIT"),
            (Method, "Config.LIMIT"),
            (Gap, "Config.LIMIT|x"),
            (Constant, "x"),
        ],
    );
    let cases: &[(&str, &str)] = &[
        ("Config.retries", "    # Retry budget.\n    retries = 3\n"),
        ("Config.name", "    name: str\n"),
        // A nested class header runs to its first member; decorators
        // belong to it.
        ("Config.Meta", "    class Meta:\n"),
        ("Config.Meta.ordering", "        ordering = [\"name\"]\n"),
        (
            "Config.Meta.label",
            "        def label(self) -> str:\n            return \"meta\"\n",
        ),
        ("Config.Entry", "    @dataclass\n    class Entry:\n"),
        ("Config.Entry.key", "        key: str\n"),
    ];
    for (name, want) in cases {
        assert_eq!(span_text(Language::Python, PY_MEMBERS, Method, name), *want);
    }
    let header = span_text(Language::Python, PY_MEMBERS, Class, "Config");
    assert_eq!(header, "class Config:\n    \"\"\"Settings.\"\"\"\n\n");
}

/// Classes nested several levels deep split at every level; a nested class
/// with no members of its own stays one entity.
#[test]
fn python_nested_classes_split_at_every_level() {
    let src = "\
class A:
    class B:
        \"\"\"Doc.\"\"\"

        class C:
            def deep(self):
                return 3

        def m(self):
            return 2

    class Empty:
        pass

    def k(self):
        return 1
";
    expect(
        Language::Python,
        src,
        &[
            (Class, "A"),
            (Method, "A.B"),
            (Method, "A.B.C"),
            (Method, "A.B.C.deep"),
            (Gap, "A.B.C.deep|A.B.m"),
            (Method, "A.B.m"),
            (Gap, "A.B.m|A.Empty"),
            (Method, "A.Empty"),
            (Gap, "A.Empty|A.k"),
            (Method, "A.k"),
        ],
    );
    assert_eq!(
        span_text(Language::Python, src, Method, "A.B"),
        "    class B:\n        \"\"\"Doc.\"\"\"\n\n"
    );
    assert_eq!(
        span_text(Language::Python, src, Method, "A.Empty"),
        "    class Empty:\n        pass\n"
    );
}

/// Nesting deeper than `MAX_CLASS_NESTING` keeps the innermost class whole
/// instead of recursing further, and still tiles.
#[test]
fn python_nesting_beyond_the_limit_is_kept_whole() {
    use super::MAX_CLASS_NESTING;
    let levels = MAX_CLASS_NESTING + 3;
    let mut src = String::new();
    for d in 0..levels {
        src.push_str(&format!("{}class L{d}:\n", "    ".repeat(d)));
    }
    src.push_str(&format!("{}def f(self):\n", "    ".repeat(levels)));
    src.push_str(&format!("{}pass\n", "    ".repeat(levels + 1)));
    let names: Vec<String> = parse_ok(Language::Python, &src)
        .into_iter()
        .map(|e| e.name)
        .collect();
    // L0 is the class; L1 .. L{MAX} are split headers; the next level is
    // the deepest entity and holds the rest whole.
    assert_eq!(names.len(), MAX_CLASS_NESTING + 2, "{names:?}");
    let deepest = (0..=MAX_CLASS_NESTING + 1)
        .map(|d| format!("L{d}"))
        .collect::<Vec<_>>()
        .join(".");
    assert_eq!(names.last(), Some(&deepest));
    assert!(!names.iter().any(|n| n.ends_with(".f")), "{names:?}");
}

#[test]
fn typescript_class_properties_are_members() {
    expect(
        Language::TypeScript,
        TS_MEMBERS,
        &[
            (Class, "Store"),
            (Method, "Store.items"),
            (Method, "Store.MAX"),
            (Method, "Store.tag"),
            (Method, "Store.reads"),
            (Gap, "Store.reads|Store.Inner"),
            (Method, "Store.Inner"),
            (Gap, "Store.Inner|Store.add"),
            (Method, "Store.add"),
            // Index signatures have no name to match on.
            (Gap, "Store.add|Store.label"),
            (Method, "Store.label"),
            (Gap, "Store.label|Shape"),
            (Class, "Shape"),
            (Method, "Shape.sides"),
            (Method, "Shape.area"),
            (Gap, "Shape.area|$"),
        ],
    );
    let cases: &[(&str, &str)] = &[
        ("Store.items", "  private items: T[] = [];\n"),
        ("Store.reads", "  /** Count of reads. */\n  reads = 0;"),
        ("Shape.sides", "  abstract sides: number;\n"),
    ];
    for (name, want) in cases {
        assert_eq!(
            span_text(Language::TypeScript, TS_MEMBERS, Method, name),
            *want
        );
    }
    // A class expression held by a property is kept whole.
    let inner = span_text(Language::TypeScript, TS_MEMBERS, Method, "Store.Inner");
    assert!(inner.starts_with("  static Inner = class {\n"), "{inner:?}");
    assert!(inner.ends_with("    }\n  };\n"), "{inner:?}");
    // The same source parses identically as TSX.
    assert_eq!(
        parse_ok(Language::Tsx, TS_MEMBERS),
        parse_ok(Language::TypeScript, TS_MEMBERS)
    );
}

#[test]
fn javascript_class_fields_are_members() {
    expect(
        Language::JavaScript,
        JS_MEMBERS,
        &[
            (Class, "Counter"),
            (Method, "Counter.#count"),
            (Method, "Counter.instances"),
            (Method, "Counter.step"),
            (Gap, "Counter.step|Counter.inc"),
            (Method, "Counter.inc"),
            (Gap, "Counter.inc|$"),
        ],
    );
}

#[test]
fn class_member_fixtures_tile_with_edits() {
    // The tiling invariant holds for the fixtures and for every prefix that
    // still parses (truncated files, files without a trailing newline).
    for (lang, src) in [
        (Language::Python, PY_MEMBERS),
        (Language::TypeScript, TS_MEMBERS),
        (Language::JavaScript, JS_MEMBERS),
    ] {
        parse_ok(lang, src);
        parse_ok(lang, src.trim_end());
        parse_ok(lang, &src.replace('\n', "\r\n"));
        for (i, _) in src.char_indices().filter(|(_, c)| *c == '\n') {
            if parse_entities(lang, &src[..i]).is_ok() {
                parse_ok(lang, &src[..i]);
            }
        }
    }
    // One-line classes and several members on one line still tile.
    parse_ok(Language::TypeScript, "class A { x = 1; y = 2; m() {} }\n");
    parse_ok(Language::JavaScript, "class A { x = 1; y = 2 }");
    parse_ok(Language::Python, "class A:\n    x = 1; y = 2\n");
    parse_ok(Language::Python, "class A: x = 1\n");
}

/// A field next to a method merges independently of it: one side edits the
/// field, the other the method, and the result is a clean entity merge.
#[test]
fn field_and_sibling_method_edits_merge_cleanly() {
    use crate::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeStrategy};
    use std::path::Path;
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        (
            "a.py",
            "class C:\n    def m(self):\n        return 1\n    x = 1\n",
            "class C:\n    def m(self):\n        return 2\n    x = 1\n",
            "class C:\n    def m(self):\n        return 1\n    x = 2\n",
            "class C:\n    def m(self):\n        return 2\n    x = 2\n",
        ),
        (
            "a.ts",
            "class C {\n  m() { return 1; }\n  x = 1;\n}\n",
            "class C {\n  m() { return 1; }\n  x = 2;\n}\n",
            "class C {\n  m() { return 2; }\n  x = 1;\n}\n",
            "class C {\n  m() { return 2; }\n  x = 2;\n}\n",
        ),
    ];
    for (path, base, ours, theirs, want) in cases {
        let r = merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .expect("merge");
        assert_eq!(r.outcome, MergeOutcome::Clean(want.to_string()), "{path}");
        assert_eq!(r.strategy, MergeStrategy::Entity, "{path}");
    }
    // Both sides changing the same field still conflicts.
    let base = "class C:\n    x = 1\n\n    def m(self):\n        pass\n";
    let ours = "class C:\n    x = 2\n\n    def m(self):\n        pass\n";
    let theirs = "class C:\n    x = 3\n\n    def m(self):\n        pass\n";
    let r = merge_files_report(
        Path::new("a.py"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge");
    assert!(r.outcome.conflicts() > 0, "{r:?}");
}

/// Registry invariants every pack must keep: unique names, extensions and
/// file names, lower-case extensions, bare file names, and a registered pack
/// behind each constant.
#[test]
fn language_pack_registry_is_consistent() {
    let mut names = HashSet::new();
    let mut exts = HashSet::new();
    let mut files = HashSet::new();
    for pack in packs() {
        assert!(names.insert(pack.name()), "two packs named {}", pack.name());
        assert_eq!(pack.name(), pack.name().to_ascii_lowercase());
        for ext in pack.extensions() {
            assert!(exts.insert(*ext), "two packs claim .{ext}");
            assert_eq!(*ext, ext.to_ascii_lowercase(), "{}", pack.name());
            assert!(!ext.starts_with('.'), "{}: .{ext}", pack.name());
        }
        for file in pack.filenames() {
            assert!(files.insert(*file), "two packs claim file name {file}");
            assert!(!file.is_empty(), "{}: empty file name", pack.name());
            assert!(
                !file.contains(['/', '\\']),
                "{}: file name {file} has a directory",
                pack.name()
            );
            // A glob holds one `*` and some literal text around it.
            assert!(
                file.matches('*').count() <= 1 && *file != "*",
                "{}: file name glob {file} needs exactly one `*` and literal text",
                pack.name()
            );
        }
        // A fallback must be another registered pack.
        if let Some(f) = pack.fallback() {
            assert!(
                f.pack().is_some(),
                "{}: fallback {f} not registered",
                pack.name()
            );
            assert_ne!(f.name(), pack.name());
        }
        Parser::new()
            .set_language(&pack.grammar())
            .unwrap_or_else(|e| panic!("{}: {e}", pack.name()));
    }
    assert_eq!(packs().count(), Grammar::COUNT);
    let builtins = [
        (Language::TypeScript, "typescript"),
        (Language::Tsx, "tsx"),
        (Language::JavaScript, "javascript"),
        (Language::Python, "python"),
        (Language::Go, "go"),
    ];
    for (lang, name) in builtins {
        assert_eq!(lang.name(), name);
        assert!(lang.pack().is_some(), "{name} is not registered");
        assert_eq!(Language::from_name(name), Some(lang));
        assert_eq!(format!("{lang:?}"), name);
    }
    assert_eq!(Language::all().count(), Grammar::COUNT);
    assert_eq!(Language::from_name("cobol"), None);
}

/// Pack hooks the merge engine and checks consult instead of naming a
/// language.
#[test]
fn language_pack_hooks() {
    assert!(!Language::Go.nests_members());
    for lang in [
        Language::TypeScript,
        Language::Tsx,
        Language::JavaScript,
        Language::Python,
    ] {
        assert!(lang.nests_members(), "{lang}");
        assert!(!lang.may_repeat("init"), "{lang}");
    }
    assert!(Language::Go.may_repeat("init") && Language::Go.may_repeat("_"));
    assert!(!Language::Go.may_repeat("main"));
}

/// `src` repeated until it is at least `PARALLEL_MIN_BYTES` long, so
/// [`parse_entities_many`] takes its threaded path.
fn big(src: &str) -> String {
    src.repeat(PARALLEL_MIN_BYTES / src.len().max(1) + 1)
}

#[test]
fn parsing_many_versions_matches_parsing_each() {
    let big_ts = big(TS);
    let big_py = big(PY);
    let big_go = big(GO);
    let big_bad_py = format!("{big_py}def f(:\n");
    let big_js = big(JS);
    let jsx = big("export const A = () => <b/>;\n");
    // The threaded path must see real entities, not only syntax errors.
    for (lang, src) in [
        (Language::TypeScript, &big_ts),
        (Language::JavaScript, &big_js),
        (Language::Python, &big_py),
        (Language::Go, &big_go),
        (Language::TypeScript, &jsx),
    ] {
        assert!(parse_entities(lang, src).is_ok(), "{lang:?}");
    }
    // (lang, three versions): small and big, clean and broken, the TSX retry.
    let cases: Vec<(Language, [&str; 3])> = vec![
        (Language::TypeScript, [TS, TS, TS]),
        (Language::TypeScript, [&big_ts, TS, &big_ts]),
        (Language::TypeScript, [&jsx, &big_ts, &jsx]),
        (Language::JavaScript, [JS, &big_js, ""]),
        (Language::Python, [&big_py, &big_bad_py, &big_py]),
        (Language::Python, [&big_bad_py, &big_py, "def f(:\n"]),
        (Language::Go, [&big_go, GO, &big_go]),
        (Language::Go, [&big_go, "package p\nfunc F( {\n", &big_go]),
    ];
    for (lang, srcs) in cases {
        let want = srcs.map(|s| parse_entities(lang, s));
        for round in 0..3 {
            assert_eq!(
                parse_entities_many(lang, srcs),
                want,
                "{lang:?} round {round}"
            );
        }
    }
    // Any number of sources, including none and one.
    assert_eq!(parse_entities_many::<0>(Language::Go, []), []);
    assert_eq!(
        parse_entities_many(Language::Go, [big_go.as_str()]),
        [parse_entities(Language::Go, &big_go)]
    );
    let four = [big_py.as_str(), PY, &big_bad_py, &big_py];
    assert_eq!(
        parse_entities_many(Language::Python, four),
        four.map(|s| parse_entities(Language::Python, s))
    );
}

#[test]
fn parsing_many_versions_with_trees_matches_parsing_each() {
    let big_go = big(GO);
    let bad = "package p\nfunc F( {\n";
    let srcs = [big_go.as_str(), bad, big_go.as_str()];
    let got = parse_with_tree_many(Language::Go, srcs);
    for (src, got) in srcs.iter().zip(&got) {
        let want = parse_with_tree(Language::Go, src);
        match (got, want) {
            (Ok(g), Ok(w)) => {
                assert_eq!(g.entities, w.entities);
                assert_eq!(g.tree.root_node().to_sexp(), w.tree.root_node().to_sexp());
            }
            (Err(g), Err(w)) => assert_eq!(*g, w),
            _ => panic!("results differ for {src:?}"),
        }
    }
}

#[test]
fn big_versions_parse_on_helper_threads_and_small_ones_inline() {
    let parses = || CACHED_PARSES.with(|n| n.get());
    let big_py = big(PY);
    let small = "def f():\n    return 1\n";
    assert!(3 * small.len() < PARALLEL_MIN_BYTES);

    let before = parses();
    let r = parse_entities_many(Language::Python, [small, small, small]);
    assert!(r.iter().all(Result::is_ok));
    assert_eq!(parses() - before, 3, "small inputs parse on this thread");

    // An idle machine, then an overloaded one (bead yonk-dggc), then one
    // whose load is unknown: the load is pinned so the test does not depend
    // on how busy this machine is.
    let multi_core = cores().is_some_and(|n| n > 1);
    let overloaded = cores().map_or(1.0, |n| n as f64) * MAX_LOAD_PER_CORE;
    for (load, threads) in [(Some(0.0), true), (Some(overloaded), false), (None, true)] {
        let before = parses();
        let r = with_load_average(load, || {
            parse_entities_many(Language::Python, [&big_py, &big_py, &big_py])
        });
        assert!(r.iter().all(Result::is_ok));
        // On one core or under load everything stays here; otherwise only
        // the first source.
        let want = if multi_core && threads { 1 } else { 3 };
        assert_eq!(
            parses() - before,
            want,
            "load {load:?}: parses on this thread"
        );
        assert_eq!(r, [&big_py; 3].map(|s| parse_entities(Language::Python, s)));
    }
}

/// Bead yonk-dggc: when the parse of several versions takes helper threads.
/// Pure inputs (size, core count, load average), so no timing and no
/// dependence on the machine running the test.
#[test]
fn threads_pay_only_for_big_sources_on_spare_cores() {
    let big = PARALLEL_MIN_BYTES;
    let small = PARALLEL_MIN_BYTES - 1;
    let m = MAX_LOAD_PER_CORE;
    // (total bytes, cores, load average, threads?)
    let cases: &[(usize, Option<usize>, Option<f64>, bool)] = &[
        // Size: small merges stay serial whatever the machine.
        (0, Some(8), Some(0.0), false),
        (small, Some(8), Some(0.0), false),
        (big, Some(8), Some(0.0), true),
        (100 * big, Some(8), Some(0.0), true),
        // Cores: unknown or one core stays serial.
        (big, None, Some(0.0), false),
        (big, Some(1), Some(0.0), false),
        (big, Some(0), Some(0.0), false),
        (big, Some(2), Some(0.0), true),
        // Load: threads only below MAX_LOAD_PER_CORE per core.
        (big, Some(4), Some(4.0), true),
        (big, Some(4), Some(31.99), true),
        (big, Some(4), Some(32.0), false),
        (big, Some(2), Some(16.0), false),
        (big, Some(2), Some(2.5 * m), false),
        (big, Some(64), Some(40.0 * m), true),
        // Load unknown or garbage: keep the threads (the behaviour before
        // the load check), never panic.
        (big, Some(4), None, true),
        (big, Some(4), Some(f64::NAN), true),
        (big, Some(4), Some(f64::INFINITY), true),
        (big, Some(4), Some(-1.0), true),
        (big, Some(1), None, false),
        (small, Some(4), None, false),
        (usize::MAX, Some(usize::MAX), Some(f64::MAX), false),
    ];
    for &(bytes, cores, load, want) in cases {
        assert_eq!(
            threads_pay(bytes, cores, || load),
            want,
            "bytes {bytes}, cores {cores:?}, load {load:?}"
        );
    }
}

/// The load average is read only when size and cores already allow
/// threads, so small merges (most of them) never touch `/proc`.
#[test]
fn threads_pay_reads_the_load_only_when_it_matters() {
    for (bytes, cores, asked) in [
        (PARALLEL_MIN_BYTES - 1, Some(8), false),
        (PARALLEL_MIN_BYTES, Some(1), false),
        (PARALLEL_MIN_BYTES, None, false),
        (PARALLEL_MIN_BYTES, Some(8), true),
    ] {
        let read = std::cell::Cell::new(false);
        threads_pay(bytes, cores, || {
            read.set(true);
            Some(0.0)
        });
        assert_eq!(read.get(), asked, "bytes {bytes}, cores {cores:?}");
    }
}

#[test]
fn loadavg_lines_parse_or_give_none() {
    let cases: &[(&str, Option<f64>)] = &[
        ("0.69 3.41 6.67 1/185 22056\n", Some(0.69)),
        ("16.00 15.20 12.01 17/900 1", Some(16.0)),
        ("  2.5", Some(2.5)),
        ("", None),
        ("\n", None),
        ("abc 1.0 2.0", None),
        ("1,5 2 3", None),
    ];
    for &(line, want) in cases {
        assert_eq!(parse_loadavg(line), want, "{line:?}");
    }
    // The real reading, where there is one, is a finite non-negative
    // number (or unknown); it never panics.
    if let Some(load) = load_average() {
        assert!(load.is_finite() && load >= 0.0, "{load}");
    }
}

/// Bead yonk-slg.69: the [`ParseThreads`] override that the differential
/// tests and the bench use decides where the sources parse, gives the same
/// results in every mode, and is restored afterwards.
#[test]
fn parse_threads_mode_routes_and_restores() {
    let parses = || CACHED_PARSES.with(|n| n.get());
    let big_py = big(PY);
    let small = "def f():\n    return 1\n";
    let want = parse_entities_many(Language::Python, [&big_py, small, &big_py]);
    for (mode, srcs, here) in [
        (ParseThreads::Serial, [big_py.as_str(), small, &big_py], 3),
        (ParseThreads::Always, [small, small, small], 1),
    ] {
        let before = parses();
        let got = with_parse_threads(mode, || parse_entities_many(Language::Python, srcs));
        assert_eq!(parses() - before, here, "{mode:?}: parses on this thread");
        assert_eq!(got, srcs.map(|s| parse_entities(Language::Python, s)));
    }
    let got = with_parse_threads(ParseThreads::Serial, || {
        with_parse_threads(ParseThreads::Always, || {
            parse_entities_many(Language::Python, [&big_py, small, &big_py])
        })
    });
    assert_eq!(got, want);
    // The default comes back after each call, even one that panics.
    assert_eq!(PARSE_THREADS.with(std::cell::Cell::get), ParseThreads::Auto);
    let r = std::panic::catch_unwind(|| {
        with_parse_threads(ParseThreads::Serial, || panic!("boom"));
    });
    assert!(r.is_err());
    assert_eq!(PARSE_THREADS.with(std::cell::Cell::get), ParseThreads::Auto);
}

#[test]
fn work_beside_runs_on_a_helper_thread_where_threads_pay() {
    let here = || std::thread::current().id();
    let ask = |mode, n: usize| {
        let ask = || (here(), PARSE_THREADS.with(std::cell::Cell::get));
        with_parse_threads(mode, || beside(n, ask, |answer| [answer(), answer()]))
    };
    let (serial, always) = (ParseThreads::Serial, ParseThreads::Always);
    assert_eq!(ask(serial, usize::MAX), [Some((here(), serial)); 2]);
    assert_eq!(
        ask(ParseThreads::Auto, 1)[0].map(|(at, _)| at),
        Some(here())
    );
    let [first, second] = ask(always, 1);
    assert!(first.is_some_and(|(at, mode)| at != here() && mode == always));
    assert_eq!(second, Some((here(), always)));
}

#[test]
fn work_beside_that_panics_gives_no_answer() {
    let always = |f: &dyn Fn()| with_parse_threads(ParseThreads::Always, f);
    always(&|| assert_eq!(beside(1, || panic!("boom"), |answer| answer()), None::<()>));
    // Also when nothing asks.
    always(&|| assert_eq!(beside(1, || panic!("boom"), |_| 1), 1));
}

/// A merge that conflicts doesn't wait for the parses of an answer it won't ask.
#[test]
fn work_beside_is_cancelled_when_nothing_asks() {
    let src = big(PY);
    let (tx, rx) = std::sync::mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let ask = || loop {
        if let Err(e) = parse_entities(Language::Python, &src) {
            tx.lock().unwrap().send(e).unwrap();
            return;
        }
    };
    with_parse_threads(ParseThreads::Always, || beside(1, ask, |_| ()));
    assert!(matches!(rx.try_recv(), Ok(ParseError::Cancelled(_))));
}

#[test]
fn python_definitions_nested_in_top_level_blocks() {
    let src = "\
import typing as t

if not t.TYPE_CHECKING:

    def __getattr__(name):
        raise AttributeError(name)
elif   X  and\\
        Y:
    @cache
    def f():
        pass
else:
    class C:
        x = 1

        def m(self):
            pass

try:
    from fast import g
except (ImportError, OSError) as e:
    def g():
        pass
else:
    def h():
        pass
finally:
    def k():
        pass

with ctx() as c:
    if A:
        def deep():
            pass

if B:
    x = 1
";
    expect(
        Language::Python,
        src,
        &[
            (Import, "import"),
            (Gap, "import|if not t.TYPE_CHECKING/__getattr__"),
            (Function, "if not t.TYPE_CHECKING/__getattr__"),
            (
                Gap,
                "if not t.TYPE_CHECKING/__getattr__|if not t.TYPE_CHECKING/elif X and\\ Y/f",
            ),
            (Function, "if not t.TYPE_CHECKING/elif X and\\ Y/f"),
            (
                Gap,
                "if not t.TYPE_CHECKING/elif X and\\ Y/f|if not t.TYPE_CHECKING/else/C",
            ),
            (Class, "if not t.TYPE_CHECKING/else/C"),
            (Method, "if not t.TYPE_CHECKING/else/C.x"),
            (
                Gap,
                "if not t.TYPE_CHECKING/else/C.x|if not t.TYPE_CHECKING/else/C.m",
            ),
            (Method, "if not t.TYPE_CHECKING/else/C.m"),
            (
                Gap,
                "if not t.TYPE_CHECKING/else/C.m|try/except (ImportError, OSError) as e/g",
            ),
            (Function, "try/except (ImportError, OSError) as e/g"),
            (Gap, "try/except (ImportError, OSError) as e/g|try/else/h"),
            (Function, "try/else/h"),
            (Gap, "try/else/h|try/finally/k"),
            (Function, "try/finally/k"),
            (Gap, "try/finally/k|with ctx() as c/if A/deep"),
            (Function, "with ctx() as c/if A/deep"),
            (Gap, "with ctx() as c/if A/deep|if B"),
            // An `if` with no definitions in it is a keyed statement.
            (Statement, "if B"),
        ],
    );
    // The nested function owns its indented lines.
    assert_eq!(
        span_text(Language::Python, src, Function, "try/finally/k"),
        "    def k():\n        pass\n"
    );
}

#[test]
fn typescript_definitions_nested_in_top_level_blocks() {
    let src = "\
if (process.env.DEBUG) {
  function f(): number {
    return 1;
  }
  const g = () => 2;
  const n = 3;
} else if (Y) {
  class C {
    m() {}
  }
} else {
  function h() {}
}

try {
  function t() {}
} catch (e) {
  function u() {}
} finally {
  function v() {}
}

if (Z) { function inline() {} }
";
    expect(
        Language::TypeScript,
        src,
        &[
            (Gap, "^|if (process.env.DEBUG)/f"),
            (Function, "if (process.env.DEBUG)/f"),
            (Function, "if (process.env.DEBUG)/g"),
            (
                Gap,
                "if (process.env.DEBUG)/g|if (process.env.DEBUG)/else/if (Y)/C",
            ),
            (Class, "if (process.env.DEBUG)/else/if (Y)/C"),
            (Method, "if (process.env.DEBUG)/else/if (Y)/C.m"),
            (
                Gap,
                "if (process.env.DEBUG)/else/if (Y)/C.m|if (process.env.DEBUG)/else/if (Y)/else/h",
            ),
            (Function, "if (process.env.DEBUG)/else/if (Y)/else/h"),
            (Gap, "if (process.env.DEBUG)/else/if (Y)/else/h|try/t"),
            (Function, "try/t"),
            (Gap, "try/t|try/catch/u"),
            (Function, "try/catch/u"),
            (Gap, "try/catch/u|try/finally/v"),
            (Function, "try/finally/v"),
            (Gap, "try/finally/v|$"),
        ],
    );
    // JavaScript shares the collector.
    let js = "if (A) {\n  function f() {}\n}\n";
    expect(
        Language::JavaScript,
        js,
        &[
            (Gap, "^|if (A)/f"),
            (Function, "if (A)/f"),
            (Gap, "if (A)/f|$"),
        ],
    );
}

#[test]
fn python_definitions_nested_in_top_level_loops() {
    let src = "\
for name in NAMES:
    def f():
        pass
else:
    def g():
        pass

while   not  done:
    class C:
        def m(self):
            pass
else:
    def h():
        pass

for i in range(3):
    if i:
        def deep():
            pass
";
    expect(
        Language::Python,
        src,
        &[
            (Gap, "^|for name in NAMES/f"),
            (Function, "for name in NAMES/f"),
            (Gap, "for name in NAMES/f|for name in NAMES/else/g"),
            (Function, "for name in NAMES/else/g"),
            (Gap, "for name in NAMES/else/g|while not done/C"),
            (Class, "while not done/C"),
            (Method, "while not done/C.m"),
            (Gap, "while not done/C.m|while not done/else/h"),
            (Function, "while not done/else/h"),
            (Gap, "while not done/else/h|for i in range(3)/if i/deep"),
            (Function, "for i in range(3)/if i/deep"),
        ],
    );
    // Inside another block too.
    let nested = "if A:\n    for x in xs:\n        def f():\n            pass\n";
    expect(
        Language::Python,
        nested,
        &[
            (Gap, "^|if A/for x in xs/f"),
            (Function, "if A/for x in xs/f"),
        ],
    );
}

#[test]
fn typescript_definitions_in_bare_blocks_and_declare_global() {
    let src = "\
declare global {
  interface Window {
    app: App;
  }
  namespace NodeJS {
    interface ProcessEnv {
      DEBUG?: string;
    }
  }
  function helper(): void;
  var count: number;
}

{
  function f() {}
  {
    class C {
      m() {}
    }
  }
}

if (X) {
  {
    function g() {}
  }
}
";
    expect(
        Language::TypeScript,
        src,
        &[
            (Gap, "^|declare global/Window"),
            (Class, "declare global/Window"),
            (Method, "declare global/Window.app"),
            (Gap, "declare global/Window.app|declare global/NodeJS"),
            (Type, "declare global/NodeJS"),
            (Function, "declare global/helper"),
            (Gap, "declare global/helper|{}/f"),
            (Function, "{}/f"),
            (Gap, "{}/f|{}/{}/C"),
            (Class, "{}/{}/C"),
            (Method, "{}/{}/C.m"),
            (Gap, "{}/{}/C.m|if (X)/{}/g"),
            (Function, "if (X)/{}/g"),
            (Gap, "if (X)/{}/g|$"),
        ],
    );
    // JavaScript shares the collector.
    let js = "{\n  function f() {}\n}\n";
    expect(
        Language::JavaScript,
        js,
        &[(Gap, "^|{}/f"), (Function, "{}/f"), (Gap, "{}/f|$")],
    );
    // Other ambient declarations stay top-level entities.
    let ambient =
        "declare module \"a/b\" {\n  function f(): void;\n}\ndeclare function g(): void;\n";
    expect(
        Language::TypeScript,
        ambient,
        &[(Type, "\"a/b\""), (Function, "g")],
    );
}

#[test]
fn bare_blocks_nest_only_so_deep() {
    let mut src = String::new();
    for i in 0..MAX_BLOCK_DEPTH + 1 {
        src.push_str(&format!("{{\nfunction f{i}() {{}}\n"));
    }
    src.push_str(&"}\n".repeat(MAX_BLOCK_DEPTH + 1));
    let names: Vec<String> = parse_ok(Language::TypeScript, &src)
        .into_iter()
        .filter(|e| e.kind == Function)
        .map(|e| e.name)
        .collect();
    assert_eq!(names.len(), MAX_BLOCK_DEPTH, "{names:?}");
    assert_eq!(names[1], "{}/{}/f1");
}

#[test]
fn blocks_nest_only_so_deep() {
    let mut src = String::new();
    let mut indent = String::new();
    for i in 0..MAX_BLOCK_DEPTH + 1 {
        src.push_str(&format!("{indent}if C{i}:\n"));
        indent.push_str("    ");
        src.push_str(&format!("{indent}def f{i}():\n{indent}    pass\n"));
    }
    let names: Vec<String> = parse_ok(Language::Python, &src)
        .into_iter()
        .filter(|e| e.kind == Function)
        .map(|e| e.name)
        .collect();
    assert_eq!(names.len(), MAX_BLOCK_DEPTH, "{names:?}");
    assert_eq!(names[1], "if C0/if C1/f1");
}

#[test]
fn parse_with_tree_returns_the_entities_and_their_tree() {
    let tsx: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TSX.into();
    let jsx_in_ts = "export function App() {\n  return <div>hi</div>;\n}\n";
    // (lang, source, grammar the returned tree must come from)
    let cases: Vec<(Language, &str, tree_sitter::Language)> = vec![
        (
            Language::TypeScript,
            TS,
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        ),
        (
            Language::JavaScript,
            JS,
            tree_sitter_javascript::LANGUAGE.into(),
        ),
        (Language::Python, PY, tree_sitter_python::LANGUAGE.into()),
        (Language::Go, GO, tree_sitter_go::LANGUAGE.into()),
        // The TSX retry hands back the retried tree, not the failed one.
        (Language::TypeScript, jsx_in_ts, tsx),
    ];
    for (lang, src, grammar) in cases {
        let parsed = parse_with_tree(lang, src).unwrap_or_else(|e| panic!("{lang:?}: {e}"));
        assert_eq!(parsed.entities, parse_ok(lang, src), "{lang:?}");
        let root = parsed.tree.root_node();
        assert!(!root.has_error(), "{lang:?}: tree has an error");
        assert_eq!(root.end_byte(), src.len(), "{lang:?}: tree is not of src");
        assert_eq!(parsed.tree.language().name(), grammar.name(), "{lang:?}");
    }
}

#[test]
fn parse_with_tree_parses_once_and_fails_like_parse_entities() {
    let parses = || CACHED_PARSES.with(|n| n.get());
    let before = parses();
    assert!(parse_with_tree(Language::Python, PY).is_ok());
    assert_eq!(parses() - before, 1, "one parse for entities and tree");
    // (lang, source with a syntax error)
    let bad = [
        (Language::Python, "def f(:\n    pass\n"),
        (Language::TypeScript, "function f( {\n"),
        (Language::Go, "package p\n\nfunc f( {\n"),
    ];
    for (lang, src) in bad {
        let want = parse_entities(lang, src).expect_err("syntax error");
        let got = parse_with_tree(lang, src).err().expect("syntax error");
        assert_eq!(got, want, "{lang:?}");
    }
}

/// `*` in a `filenames()` entry stands for one or more characters.
#[test]
fn file_name_globs_match() {
    use super::file_name_glob_matches as m;
    let cases: &[(&str, &str, bool)] = &[
        ("Dockerfile.*", "Dockerfile.dev", true),
        ("Dockerfile.*", "Dockerfile.a.b", true),
        ("Dockerfile.*", "Dockerfile.", false),
        ("Dockerfile.*", "Dockerfile", false),
        ("Dockerfile.*", "dockerfile.dev", false),
        ("Dockerfile.*", "xDockerfile.dev", false),
        ("*.Dockerfile", "api.Dockerfile", true),
        ("*.Dockerfile", ".Dockerfile", false),
        ("*.Dockerfile", "api.Dockerfile.bak", false),
        ("*.Dockerfile", "api.dockerfile", false),
        ("a*b", "ab", false),
        ("a*b", "axb", true),
        ("a*b", "aXYZb", true),
        // Overlapping prefix and suffix need room for the `*`.
        ("ab*ba", "aba", false),
        ("ab*ba", "abba", false),
        ("ab*ba", "abxba", true),
        // No `*`, or more than one: never a glob match.
        ("Dockerfile", "Dockerfile", false),
        ("a**", "abc", false),
        ("*a*", "bab", false),
        // Non-ASCII names: byte lengths, no slicing.
        ("é*", "éé", true),
        ("é*", "é", false),
    ];
    for (pattern, name, want) in cases {
        assert_eq!(m(pattern, name), *want, "{pattern} vs {name}");
    }
}

/// The `(kind, name)` of every named (non-interstitial) entity.
fn named(lang: Language, src: &str) -> Vec<(EntityKind, String)> {
    kinds_and_names(lang, src)
        .into_iter()
        .filter(|(k, _)| *k != Gap)
        .collect()
}

#[test]
fn keyed_top_level_statements_are_their_own_entities() {
    let js = "\
'use strict';
function f() {}
exports.version = '1.0';
module.exports.x += 2;
app.locals['a b'] = 1;
// Routes.
app.get('/users', list);
describe(`router`, function () {});
app.use(logger);
describe(`a ${b}`, function () {});
foo().bar = 1;
it('issue #12', () => {});
";
    let want = [
        (Function, "f"),
        (Statement, "exports.version ="),
        (Statement, "module.exports.x +="),
        (Statement, "app.locals['a b'] ="),
        (Statement, "app.get('/users')"),
        (Statement, "describe('router')"),
        (Statement, "it('issue %2312')"),
    ];
    let want: Vec<(EntityKind, String)> = want.iter().map(|(k, n)| (*k, n.to_string())).collect();
    for lang in [Language::JavaScript, Language::TypeScript] {
        assert_eq!(named(lang, js), want, "{lang:?}");
    }
    // A leading comment belongs to the statement.
    assert_eq!(
        span_text(Language::JavaScript, js, Statement, "app.get('/users')"),
        "// Routes.\napp.get('/users', list);\n"
    );

    let py = "\
import os

X = 1
app.config['DEBUG'] = True
__all__ += ['f']
warnings.filterwarnings(\"ignore\", category=DeprecationWarning)
register(f)
log(f\"x{y}\")
a, b = 1, 2

if TYPE_CHECKING:
    import typing
";
    assert_eq!(
        named(Language::Python, py),
        [
            (Import, "import"),
            (Constant, "X"),
            (Statement, "app.config['DEBUG'] ="),
            (Statement, "__all__ +="),
            (Statement, "warnings.filterwarnings('ignore')"),
            (Statement, "if TYPE_CHECKING"),
        ]
        .map(|(k, n)| (k, n.to_string()))
    );
}

#[test]
fn repeated_statement_keys_stay_interstitial() {
    let js = "\
function f() {}
app.get('/a', one);
app.get('/a', two);
exports.v = 1;
function g() {}
exports.v = 2;
app.get('/b', three);
";
    assert_eq!(
        named(Language::JavaScript, js),
        [
            (Function, "f"),
            (Function, "g"),
            (Statement, "app.get('/b')"),
        ]
        .map(|(k, n)| (k, n.to_string()))
    );
    let py = "x.a = 1\nx.a = 2\nx.b = 3\n";
    assert_eq!(
        named(Language::Python, py),
        [(Statement, "x.b =".to_string())]
    );
}

thread_local! {
    /// Progress ticks taken by the last bounded parse on this thread.
    static LAST_TICKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// What cancelled the last bounded parse on this thread (`None`: it
    /// was not cancelled).
    static LAST_CANCEL: std::cell::Cell<Option<CancelBy>> = const { std::cell::Cell::new(None) };
    /// Longest run of ticks without a new byte offset (before the end of
    /// the source) since the last [`take_max_stall`].
    static MAX_STALL: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Called by `bounded_parse_with` in test builds.
pub(super) fn record_ticks(ticks: usize) {
    LAST_TICKS.with(|t| t.set(ticks));
}

/// Called by `bounded_parse_with` in test builds on every tick.
pub(super) fn record_stall(stall: usize) {
    MAX_STALL.with(|m| m.set(m.get().max(stall)));
}

fn take_max_stall() -> usize {
    MAX_STALL.with(|m| m.replace(0))
}

fn last_ticks() -> usize {
    LAST_TICKS.with(|t| t.get())
}

/// Called by `bounded_parse_with` in test builds on every tick, so after a
/// parse it holds the last tick's verdict.
pub(super) fn record_cancel(by: Option<CancelBy>) {
    LAST_CANCEL.with(|c| c.set(by));
}

fn last_cancel() -> Option<CancelBy> {
    LAST_CANCEL.with(std::cell::Cell::get)
}

/// The fuzz input (bead yonk-slg.43) that hangs tree-sitter's TypeScript
/// parser in error recovery: selector byte, then base, ours, theirs split
/// on NUL, as the `merge_files` fuzz target reads it.
const HANG_SEED: &[u8] = include_bytes!("../../../../fuzz/seeds/merge_files/ts-parser-hang");

fn hang_parts() -> (String, String, String) {
    let mut parts = HANG_SEED[1..].splitn(3, |&b| b == 0);
    let mut next = || String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
    (next(), next(), next())
}

/// Acceptance (bead yonk-slg.43): the fuzz input that hung tree-sitter's
/// TypeScript parser is cancelled, reported as a cancelled parse (bead
/// yonk-3qpz: not a parse error), and the merge
/// takes the line fallback after a bounded amount of parser work.
///
/// Every check here is deterministic, so machine load can't fail it (bead
/// yonk-4tgj): the wall-clock cap is off, and the bound is the parser's own
/// tick count, not elapsed time. Each parse of the hang (the direct one and
/// the merge's) must stop at exactly the stall limit: a parse cancelled any
/// other way (the clock, the total budget) or not cancelled at all fails.
#[test]
fn parser_hang_is_cancelled_and_merge_falls_back_to_lines() {
    use crate::merge::{FallbackReason, MergeStrategy};
    let (base, ours, theirs) = hang_parts();
    assert_eq!(HANG_SEED[0] % 8, 0, "selector byte picks f.ts");
    // Small enough that the merge parses on this thread, where the ticks
    // are recorded (and keeps the clock override; see `parse_many`).
    assert!(base.len() + ours.len() + theirs.len() < PARALLEL_MIN_BYTES);

    // Without the wall-clock cap, so what cancels the hang is the
    // deterministic stall limit (the spin starts at the first tick): on a
    // loaded machine the clock could fire first, at a multiple of
    // `ParseLimits::CLOCK_EVERY` ticks (beads yonk-z19l, yonk-4tgj).
    let (parsed, ticks, merge_ticks, limits, report) = without_parse_clock(|| {
        let limits = ParseLimits::for_len(base.len());
        assert_eq!(limits.time, None, "clock is off here");
        let parsed = parse_entities(Language::TypeScript, &base);
        let ticks = (last_ticks(), last_cancel());
        record_ticks(0);
        record_cancel(None);
        let report = crate::merge::merge_files_report(
            std::path::Path::new("f.ts"),
            &base,
            &ours,
            &theirs,
            &crate::MergeOptions::default(),
        );
        let merge_ticks = (last_ticks(), last_cancel());
        (parsed, ticks, merge_ticks, limits, report)
    });
    assert_eq!(parsed, Err(ParseError::Cancelled(Language::TypeScript)));
    // The spin never reaches a new offset, so the stall limit trips on the
    // tick after it: far below the total budget, and a fixed amount of work
    // (unbounded, this ran for minutes and grew memory ~16 MB/s).
    let stall_cut = limits.stall_ticks + 2;
    assert!(stall_cut < limits.tick_floor);
    let by_stall = (stall_cut, Some(CancelBy::Stall));
    assert_eq!(ticks, by_stall, "direct parse stopped by the stall limit");
    // The merge's own (last) parse stopped the same way.
    assert_eq!(
        merge_ticks, by_stall,
        "merge's parse stopped by the stall limit"
    );
    let report = report.expect("merge returns Ok");
    assert_eq!(
        report.strategy,
        MergeStrategy::Line(FallbackReason::ParseCancelled)
    );

    // The cached parser was reset: the next parse on this thread is clean.
    parse_ok(Language::TypeScript, TS);
}

/// Each limit cancels on its own, deterministically for the tick limits, and
/// a cancelled parse leaves the cached parser usable.
#[test]
fn every_parse_limit_cancels() {
    let src = big_typescript(2_000);
    // The real tick limits, with a clock that a loaded machine can't reach
    // (one second could be, and would cancel this parse: bead yonk-z19l).
    let generous = ParseLimits {
        time: Some(std::time::Duration::from_secs(3_600)),
        ..ParseLimits::for_len_clock(src.len(), true)
    };
    let cases = [
        ("generous", generous, None),
        (
            "tick budget",
            ParseLimits {
                tick_floor: 10,
                ticks_per_byte: 0,
                ..generous
            },
            Some(CancelBy::Budget),
        ),
        (
            "clock",
            ParseLimits {
                time: Some(std::time::Duration::ZERO),
                ..generous
            },
            Some(CancelBy::Clock),
        ),
        // With the clock off only the tick limits apply: the parse that
        // a zero clock cancels completes.
        (
            "no clock",
            ParseLimits {
                time: None,
                ..generous
            },
            None,
        ),
    ];
    let grammar = grammar_for(Language::TypeScript).expect("registered");
    for (name, limits, by) in cases {
        let result = with_parser(Language::TypeScript, grammar, |parser| {
            bounded_parse_with(parser, &src, limits)
        })
        .expect("parser");
        match result {
            Ok(tree) => assert!(by.is_none() && !tree.root_node().has_error(), "{name}"),
            Err(e) => assert!(by.is_some() && e == Some(Cancelled), "{name}: {e:?}"),
        }
        assert_eq!(last_cancel(), by, "{name}: cancelled by this limit");
        if name == "tick budget" {
            assert_eq!(last_ticks(), 11, "{name}");
        }
        // The cached parser starts clean after a cancel.
        let reparsed = without_parse_clock(|| parse_entities(Language::TypeScript, &src));
        assert!(reparsed.is_ok(), "{name}");
    }
}

/// Acceptance (no slowdown, no lost entity merges): normal code stays far
/// inside the limits, so it is never cancelled. Timing itself is covered by
/// `parse_speed_5000_lines_under_20ms`.
#[test]
fn normal_code_stays_far_inside_the_parse_limits() {
    let big = big_typescript(5_000);
    let cases = [
        (Language::TypeScript, TS),
        (Language::JavaScript, JS),
        (Language::Python, PY),
        (Language::Go, GO),
        (Language::TypeScript, big.as_str()),
    ];
    for (lang, src) in cases {
        let limits = ParseLimits::for_len(src.len());
        take_max_stall();
        // Only the tick counts matter here; the clock could cancel the big
        // parse on a loaded machine (bead yonk-z19l).
        without_parse_clock(|| parse_ok(lang, src));
        let stall = take_max_stall();
        assert!(stall * 4 <= limits.stall_ticks, "{lang:?}: stall {stall}");
        let ticks = last_ticks();
        assert!(
            ticks * 20 <= limits.tick_floor + src.len() * limits.ticks_per_byte,
            "{lang:?}: {ticks} ticks for {} bytes",
            src.len()
        );
    }
}

/// Bead yonk-kzsc: whichever side carries the input that hangs tree-sitter,
/// the merge falls back to exactly the line merge's answer (never a clean
/// entity merge built from a cancelled parse), the same on every run.
#[test]
fn parser_hang_on_any_side_gives_the_line_merge() {
    use crate::merge::{FallbackReason, MergeStrategy};
    let (garbage, _, _) = hang_parts();
    let fine = "export function f() {\n  return 1;\n}\n";
    let changed = "export function f() {\n  return 2;\n}\n";
    let cases = [
        (garbage.as_str(), fine, changed),
        (fine, garbage.as_str(), changed),
        (fine, changed, garbage.as_str()),
    ];
    for (i, (base, ours, theirs)) in cases.into_iter().enumerate() {
        let want = crate::line::merge_lines(base, ours, theirs, &crate::line::Labels::default());
        for _ in 0..2 {
            let report = crate::merge::merge_files_report(
                std::path::Path::new("f.ts"),
                base,
                ours,
                theirs,
                &crate::MergeOptions::default(),
            )
            .expect("merge returns Ok");
            assert_eq!(
                report.strategy,
                MergeStrategy::Line(FallbackReason::ParseCancelled),
                "case {i}"
            );
            assert_eq!(report.outcome.text(), want.text, "case {i}");
        }
    }
}

/// Bead yonk-kzsc: the work (and so the memory) a parse may take is bounded
/// linearly in the source size even when the garbage repeats, so a large
/// file of it is cancelled within its tick budget, not after minutes.
#[test]
fn repeated_hang_input_is_cancelled_within_its_tick_budget() {
    let (garbage, _, _) = hang_parts();
    for copies in [1usize, 16, 256] {
        let src = garbage.repeat(copies);
        let limits = ParseLimits::for_len(src.len());
        let start = std::time::Instant::now();
        let got = parse_entities(Language::TypeScript, &src);
        let elapsed = start.elapsed();
        assert_eq!(
            got,
            Err(ParseError::Cancelled(Language::TypeScript)),
            "{copies}"
        );
        let budget = limits.tick_floor + src.len() * limits.ticks_per_byte;
        assert!(
            last_ticks() <= budget + 1,
            "{copies}: {} ticks",
            last_ticks()
        );
        assert!(elapsed.as_secs() < 10, "{copies}: took {elapsed:?}");
    }
    parse_ok(Language::TypeScript, TS);
}

/// `YONK_PARSE_CLOCK=0` or `off` turns the wall-clock cap off (beads
/// yonk-tr7g, yonk-z6c8), and only the clock: the tick limits stay.
#[test]
fn parse_clock_env_turns_only_the_clock_off() {
    use std::ffi::OsStr;
    let cases = [
        (None, true),
        (Some("1"), true),
        (Some(""), true),
        (Some("on"), true),
        (Some("0"), false),
        (Some("off"), false),
        (Some(" OFF "), false),
    ];
    for (value, on) in cases {
        assert_eq!(parse_clock_on(value.map(OsStr::new)), on, "{value:?}");
    }
    let with = ParseLimits::for_len_clock(600 * 1024, true);
    let without = ParseLimits::for_len_clock(600 * 1024, false);
    assert_eq!(with.time, Some(std::time::Duration::from_secs(3)));
    assert_eq!(without.time, None);
    assert_eq!(
        (with.stall_ticks, with.ticks_per_byte, with.tick_floor),
        (
            without.stall_ticks,
            without.ticks_per_byte,
            without.tick_floor
        )
    );
}

/// Bead yonk-6q53: `without_parse_clock` turns the wall-clock cap off for
/// its closure only, on this thread and on the helper threads `parse_many`
/// starts for big inputs, and leaves the tick limits alone.
#[test]
fn without_parse_clock_reaches_helper_threads_and_restores() {
    fn clock_of(_: Language, _: &str) -> Result<Option<std::time::Duration>, ParseError> {
        Ok(ParseLimits::for_len(1).time)
    }
    let ambient = ParseLimits::for_len(1).time;
    let big = "x".repeat(PARALLEL_MIN_BYTES);
    let srcs = [big.as_str(); 3];
    let inside = without_parse_clock(|| {
        let limits = ParseLimits::for_len(1);
        let ticks = ParseLimits::for_len_clock(1, true);
        assert_eq!(
            (limits.stall_ticks, limits.ticks_per_byte, limits.tick_floor),
            (ticks.stall_ticks, ticks.ticks_per_byte, ticks.tick_floor)
        );
        (
            limits.time,
            parse_many(Language::Go, srcs, clock_of, true).map(Result::unwrap),
            // Nesting restores the outer override, not the ambient clock.
            without_parse_clock(|| ()),
            ParseLimits::for_len(1).time,
        )
    });
    assert_eq!(inside.0, None);
    assert_eq!(inside.1, [None; 3]);
    assert_eq!(inside.3, None);
    // Back to the process setting, here and on helper threads.
    assert_eq!(ParseLimits::for_len(1).time, ambient);
    let after = parse_many(Language::Go, srcs, clock_of, true).map(Result::unwrap);
    assert_eq!(after, [ambient; 3]);
}

/// Bead yonk-hnf5: the merge needs all three versions, so once one fails
/// to parse the rest are skipped. Small inputs parse in order on this
/// thread: a failing base costs one parse, a failing ours two.
#[test]
fn merge_parses_stop_at_the_first_failure() {
    use crate::merge::{FallbackReason, MergeStrategy};
    let parses = || CACHED_PARSES.with(|n| n.get());
    let good = "def f():\n    return 1\n";
    let edited = "def f():\n    return 2\n";
    let bad = "def f(:\n    return 1\n";
    // (versions, parses on this thread, which results are skipped)
    let cases = [
        ([bad, good, edited], 1, [false, true, true]),
        ([good, bad, edited], 2, [false, false, true]),
        ([good, edited, bad], 3, [false, false, false]),
    ];
    for (srcs, want, skips) in cases {
        let before = parses();
        let r = parse_for_merge_many(Language::Python, srcs);
        assert_eq!(parses() - before, want, "{srcs:?}");
        for (i, skip) in skips.into_iter().enumerate() {
            let is_skipped = matches!(r[i], Err(ParseError::Skipped(Language::Python)));
            assert_eq!(is_skipped, skip, "{srcs:?}: version {i}");
        }
        assert!(r
            .iter()
            .any(|x| matches!(x, Err(ParseError::Syntax { .. }))));

        // The merge still takes git's line merge as a parse error.
        let [b, o, t] = srcs;
        let report = crate::merge::merge_files_report(
            std::path::Path::new("f.py"),
            b,
            o,
            t,
            &crate::MergeOptions::default(),
        )
        .expect("merge returns Ok");
        assert_eq!(
            report.strategy,
            MergeStrategy::Line(FallbackReason::ParseError),
            "{srcs:?}"
        );
    }
    // Other callers still parse every source.
    let before = parses();
    let r = parse_entities_many(Language::Python, [bad, good, edited]);
    assert_eq!(parses() - before, 3);
    assert!(r[1].is_ok() && r[2].is_ok());
}

/// Bead yonk-hnf5: a parse running on a helper thread when another version
/// fails is cancelled at its next tick ([`ABORT`]), and the cached parser
/// is clean afterwards.
#[test]
fn a_set_abort_flag_cancels_a_running_parse() {
    let src = big_typescript(2_000);
    let set = Arc::new(AtomicBool::new(true));
    assert_eq!(
        with_abort(&set, || parse_entities(Language::TypeScript, &src)).map(|_| ()),
        Err(ParseError::Cancelled(Language::TypeScript))
    );
    assert!(last_ticks() <= 1, "cancelled at the first tick");
    assert_eq!(last_cancel(), Some(CancelBy::Abort));
    // The flag is gone once `with_abort` returns, and the parser is clean.
    parse_ok(Language::TypeScript, &src);
    let unset = Arc::new(AtomicBool::new(false));
    assert!(with_abort(&unset, || parse_entities(Language::TypeScript, &src)).is_ok());

    // Big versions parse on helper threads: a bad base stops the others,
    // or they finish first; either way the merge falls back on the base's
    // syntax error, never on a cancelled parse.
    let bad = format!("{src}function f( {{\n");
    let r = parse_for_merge_many(Language::TypeScript, [bad.as_str(), &src, &src]);
    assert!(
        matches!(r[0], Err(ParseError::Syntax { .. })),
        "{:?}",
        r[0].as_ref().err()
    );
    for x in &r[1..] {
        assert!(
            matches!(x, Ok(_) | Err(ParseError::Skipped(_))),
            "{:?}",
            x.as_ref().err()
        );
    }
}

#[test]
fn hash_and_literal_percent_23_keep_distinct_keys() {
    let js = "it('a#1', () => {});\nit('a%231', () => {});\n";
    for lang in [Language::JavaScript, Language::TypeScript] {
        assert_eq!(
            named(lang, js),
            [
                (Statement, "it('a%231')".to_string()),
                (Statement, "it('a%25231')".to_string())
            ],
            "{lang:?}"
        );
    }
    let py = "log('#')\nlog('%23')\n";
    assert_eq!(
        named(Language::Python, py),
        [
            (Statement, "log('%23')".to_string()),
            (Statement, "log('%2523')".to_string())
        ]
    );
}

#[test]
fn unescape_key_inverts_the_escapes() {
    for (raw, want) in [
        ("%", "%"),
        ("%2", "%2"),
        ("%2523", "%23"),
        ("é%23", "é#"),
        ("a%", "a%"),
        ("%é", "%é"),
        ("%2E%2F%25", "./%"),
    ] {
        assert_eq!(unescape_key(raw), want, "{raw}");
    }
    for orig in ["a#b", "%23", "%", "100%25", "é%#", "%2E", "#%", "50%"] {
        let esc = orig.replace('%', "%25").replace('#', "%23");
        assert_eq!(unescape_key(&esc), orig);
    }
}
