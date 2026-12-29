use super::scan::MODULE;
use super::*;
use std::path::PathBuf;

fn fixture(lang: &str) -> PathBuf {
    crate::test_support::manifest_dir()
        .join("src/verify/fixtures")
        .join(lang)
}

fn map(lang: &str) -> TestMap {
    TestMap::build(&fixture(lang), None).expect("fixture builds")
}

fn selected(map: &TestMap, changes: &[ChangedEntity]) -> Vec<String> {
    let sel = map.affected(changes);
    assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
    sel.tests.into_iter().map(|t| t.path).collect()
}

/// `(changed file, changed entity or None for the whole file, expected tests)`.
type Case<'a> = (&'a str, Option<&'a str>, &'a [&'a str]);

fn run_cases(lang: &str, cases: &[Case]) {
    let map = map(lang);
    for (path, entity, want) in cases {
        let change = match entity {
            Some(e) => ChangedEntity::entity(*path, *e),
            None => ChangedEntity::file(*path),
        };
        assert_eq!(
            selected(&map, &[change]),
            want.to_vec(),
            "{lang}: change {path} {entity:?}"
        );
    }
}

#[test]
fn typescript_selects_exactly_the_tests_that_reach_an_entity() {
    run_cases(
        "ts",
        &[
            // Direct import, through `fmt -> mul -> add` behind an
            // `export *` barrel, and through a renamed re-export used via a
            // namespace import (`idx.Calculator` -> `Calc.sum` -> `add`).
            (
                "src/math.ts",
                Some("add"),
                &[
                    "tests/add.test.ts",
                    "tests/calc.test.ts",
                    "tests/fmt.spec.ts",
                ],
            ),
            ("src/math.ts", Some("mul"), &["tests/fmt.spec.ts"]),
            // CommonJS destructuring `require`.
            ("src/math.ts", Some("unused"), &["tests/cjs.test.js"]),
            // A class member change selects the class's users.
            ("src/math.ts", Some("Calc.sum"), &["tests/calc.test.ts"]),
            // `.js` specifier resolving to a `.ts` file.
            ("src/format.ts", Some("shout"), &["tests/shout.test.ts"]),
            // Default import of `export default function greet`.
            ("src/greet.ts", Some("greet"), &["src/__tests__/greet.ts"]),
            ("src/greet.ts", Some("other"), &[]),
            // Top-level code: every test that loads the file, transitively.
            (
                "src/math.ts",
                None,
                &[
                    "tests/add.test.ts",
                    "tests/calc.test.ts",
                    "tests/cjs.test.js",
                    "tests/fmt.spec.ts",
                    "tests/shout.test.ts",
                ],
            ),
            (
                "src/math.ts",
                Some("^|add"),
                &[
                    "tests/add.test.ts",
                    "tests/calc.test.ts",
                    "tests/cjs.test.js",
                    "tests/fmt.spec.ts",
                    "tests/shout.test.ts",
                ],
            ),
            // A change inside a test selects that test.
            ("tests/add.test.ts", None, &["tests/add.test.ts"]),
        ],
    );
}

#[test]
fn python_selects_exactly_the_tests_that_reach_an_entity() {
    run_cases(
        "py",
        &[
            // Re-exported through `app/__init__.py`.
            ("app/core.py", Some("area"), &["tests/test_area.py"]),
            // `import app.util` then `app.util.ring(...)`.
            ("app/core.py", Some("perimeter"), &["tests/test_ring.py"]),
            (
                "app/core.py",
                Some("PI"),
                &["tests/test_area.py", "tests/test_ring.py"],
            ),
            // Used only through a `conftest.py` fixture injected by name.
            (
                "app/core.py",
                Some("Shape.describe"),
                &["tests/test_shape.py"],
            ),
            // Imported by conftest but never used.
            ("app/util.py", Some("noop"), &[]),
            // Every test loads conftest, which loads util, which loads core.
            (
                "app/core.py",
                None,
                &[
                    "tests/test_area.py",
                    "tests/test_ring.py",
                    "tests/test_shape.py",
                    "tests/unit/test_plain.py",
                ],
            ),
        ],
    );
}

#[test]
fn go_selects_exactly_the_tests_that_reach_an_entity() {
    run_cases(
        "go",
        &[
            // Same-package use.
            ("geom/geom.go", Some("Add"), &["geom/geom_test.go"]),
            ("geom/geom.go", Some("Origin"), &[]),
            // A method counts as a change to its type, which is declared in
            // another file of the package; reached across packages through
            // an aliased import and a test helper file.
            (
                "geom/scale.go",
                Some("Point.Scale"),
                &[
                    "geom/geom_test.go",
                    "render/helpers_test.go",
                    "render/show_test.go",
                ],
            ),
            ("geom/scale.go", Some("Double"), &["render/show_test.go"]),
            (
                "render/render.go",
                Some("Banner"),
                &["render/banner_test.go"],
            ),
            ("render/render.go", Some("Show"), &["render/show_test.go"]),
            (
                "render/render.go",
                None,
                &[
                    "render/banner_test.go",
                    "render/helpers_test.go",
                    "render/show_test.go",
                ],
            ),
        ],
    );
}

#[test]
fn discovers_tests_per_framework() {
    let ts = map("ts").tests();
    assert!(
        ts.iter().all(|t| t.framework == Framework::Vitest),
        "{ts:?}"
    );
    assert_eq!(ts.len(), 6);
    let py = map("py").tests();
    assert!(py.iter().all(|t| t.framework == Framework::Pytest));
    assert_eq!(
        py.iter().map(|t| t.path.as_str()).collect::<Vec<_>>(),
        [
            "tests/test_area.py",
            "tests/test_ring.py",
            "tests/test_shape.py",
            "tests/unit/test_plain.py"
        ]
    );
    let go = map("go").tests();
    assert!(go.iter().all(|t| t.framework == Framework::GoTest));
    assert_eq!(go.len(), 4);
}

#[test]
fn test_file_patterns() {
    let cases: &[(Language, &str, bool)] = &[
        (Language::TypeScript, "a/b.test.ts", true),
        (Language::TypeScript, "a/b.spec.tsx", true),
        (Language::JavaScript, "src/__tests__/x.js", true),
        (Language::TypeScript, "test.ts", false),
        (Language::TypeScript, "test.helpers.ts", false),
        (Language::TypeScript, "src/latest.ts", false),
        (Language::Python, "tests/test_x.py", true),
        (Language::Python, "x_test.py", true),
        (Language::Python, "tests/conftest.py", false),
        (Language::Python, "testing.py", false),
        (Language::Go, "x_test.go", true),
        (Language::Go, "x.go", false),
    ];
    for (lang, path, want) in cases {
        assert_eq!(support(*lang).unwrap().is_test(path), *want, "{path}");
    }
}

#[test]
fn vitest_typecheck_and_project_include_files_are_tests_when_a_config_names_them() {
    let all = map("ts_projects").tests();
    let tests: Vec<(&str, Framework)> =
        all.iter().map(|t| (t.path.as_str(), t.framework)).collect();
    // `packages/plain` has no config that enables typecheck, so its
    // `one.test-d.ts` isn't run by Vitest and stays a source file; neither
    // config names `*.test-helpers.ts`. `lib/bench/purry.test-d.ts` and
    // `jested/src/sum.test-int.js` fall outside their config's globs.
    // `jested/checks/sum.js` and `suite/test/add.ts` have no test marker:
    // their config's globs name them; `suite/test/fixtures/pairs.ts` is
    // excluded and `suite/src/*` isn't included.
    assert_eq!(
        tests,
        [
            ("packages/jested/checks/sum.js", Framework::Jest),
            ("packages/jested/it/sum.test-int.js", Framework::Jest),
            ("packages/lib/src/purry.test-d.ts", Framework::Vitest),
            ("packages/lib/src/purry.test.ts", Framework::Vitest),
            ("packages/lib/src/twice.test-prop.ts", Framework::Vitest),
            ("packages/plain/src/one.test.ts", Framework::Vitest),
            ("packages/suite/test/add.ts", Framework::Vitest),
        ]
    );
}

#[test]
fn a_types_only_change_selects_the_typecheck_file() {
    run_cases(
        "ts_projects",
        &[
            (
                "packages/lib/src/purry.ts",
                Some("purry"),
                &[
                    "packages/lib/src/purry.test-d.ts",
                    "packages/lib/src/purry.test.ts",
                ],
            ),
            (
                "packages/lib/src/purry.ts",
                Some("twice"),
                &["packages/lib/src/twice.test-prop.ts"],
            ),
            // Jest's `testMatch` picks `it/` and plain files under `checks/`.
            (
                "packages/jested/src/sum.js",
                Some("sum"),
                &[
                    "packages/jested/checks/sum.js",
                    "packages/jested/it/sum.test-int.js",
                ],
            ),
            // A plain file a Vitest `include` names is a test.
            (
                "packages/suite/src/add.ts",
                Some("add"),
                &["packages/suite/test/add.ts"],
            ),
            ("packages/suite/src/add.ts", Some("sub"), &[]),
            // An excluded fixture is a source file its test imports.
            (
                "packages/suite/test/fixtures/pairs.ts",
                Some("pairs"),
                &["packages/suite/test/add.ts"],
            ),
            (
                "packages/suite/test/add.ts",
                None,
                &["packages/suite/test/add.ts"],
            ),
            // A helper a project test imports is a source file.
            (
                "packages/lib/src/gen.test-helpers.ts",
                None,
                &["packages/lib/src/twice.test-prop.ts"],
            ),
        ],
    );
}

#[test]
fn custom_marker_patterns() {
    let cases: &[(&str, Option<&str>)] = &[
        ("src/a.test-d.ts", Some("d")),
        ("src/a.spec-d.tsx", Some("d")),
        ("a.test-prop.ts", Some("prop")),
        ("a.b.test-e2e.mjs", Some("e2e")),
        ("a.test.ts", None),
        ("test-d.ts", None),
        ("a.test-.ts", None),
        ("a.test-x-y.ts", None),
        ("a.latest-d.ts", None),
    ];
    for (path, want) in cases {
        assert_eq!(super::ecma::custom_marker(path), *want, "{path}");
    }
}

#[test]
fn runner_globs_match_like_picomatch() {
    let cases: &[(&str, &str, bool)] = &[
        ("src/**/*.test-d.ts", "src/a.test-d.ts", true),
        ("src/**/*.test-d.ts", "src/x/y/a.test-d.ts", true),
        ("src/**/*.test-d.ts", "lib/a.test-d.ts", false),
        ("src/*.ts", "src/x/a.ts", false),
        ("**/*.test-prop.ts", "a.test-prop.ts", true),
        ("**/*.test-prop.ts", "a/b/c.test-prop.ts", true),
        ("**/*.{test,spec}-d.?(c|m)[jt]s?(x)", "a/b.spec-d.mts", true),
        ("**/*.{test,spec}-d.?(c|m)[jt]s?(x)", "b.test-d.tsx", true),
        ("**/*.{test,spec}-d.?(c|m)[jt]s?(x)", "b.test-d.cjsx", true),
        ("**/*.{test,spec}-d.?(c|m)[jt]s?(x)", "b.test-d.xts", false),
        (
            "**/*.{test,spec}-d.?(c|m)[jt]s?(x)",
            "b.test-prop.ts",
            false,
        ),
        ("**/?(*.)+(spec|test).?([mc])[jt]s?(x)", "a/b.test.ts", true),
        (
            "**/?(*.)+(spec|test).?([mc])[jt]s?(x)",
            "a/b.test-int.ts",
            false,
        ),
        (
            "**/__tests__/**/*.?([mc])[jt]s?(x)",
            "x/__tests__/y/z.js",
            true,
        ),
        ("tests/**", "tests/a/b.test-e2e.ts", true),
        ("tests/**", "src/a.test-e2e.ts", false),
        ("{src,lib}/**/*.test-*.ts", "lib/a.test-int.ts", true),
        ("{src/**,e2e}/*.test-*.ts", "src/x/a.test-int.ts", true),
        ("src/[!x]*.test-d.ts", "src/a.test-d.ts", true),
        ("src/[!x]*.test-d.ts", "src/xa.test-d.ts", false),
        ("src/a?.test-d.ts", "src/ab.test-d.ts", true),
        ("src/a?.test-d.ts", "src/a/.test-d.ts", false),
        ("*(a|b)c.ts", "ababc.ts", true),
        ("*(a|b)c.ts", "abxc.ts", false),
        ("@(a|b).ts", "a.ts", true),
        ("@(a|b).ts", "ab.ts", false),
        (r"src/\*.ts", "src/*.ts", true),
        (r"src/\*.ts", "src/a.ts", false),
    ];
    for (pat, path, want) in cases {
        let g = super::ecma_glob::Glob::new(pat).unwrap_or_else(|| panic!("{pat} compiles"));
        assert_eq!(g.matches(path), *want, "{pat} vs {path}");
    }
    // Syntax not modelled exactly is refused, so the caller stays wide.
    for pat in [
        "!(a).ts",
        "{1..3}.ts",
        "(a|b).ts",
        "[[:alpha:]].ts",
        "src/[a.ts",
        "{a,b",
    ] {
        assert!(super::ecma_glob::Glob::new(pat).is_none(), "{pat}");
    }
    // No exponential blowup.
    let g = super::ecma_glob::Glob::new("**/*a*a*a*a*a*a*a*a*a*b").expect("compiles");
    assert!(!g.matches(&"a".repeat(5_000)));
}

#[test]
fn runner_configs_select_marker_files_by_their_globs() {
    const VITEST_PROJECTS: &str = r#"
import { defineConfig } from "vitest/config";
export default defineConfig({
  test: {
    projects: [
      { test: { name: "unit", include: ["src/**/*.test.ts"] } },
      { test: { name: "types", include: [], typecheck: { enabled: true, include: ["src/**/*.test-d.ts"] } } },
      { test: { name: "prop", include: ["src/**/*.test-prop.ts"], exclude: ["src/legacy/**"] } },
    ],
  },
});
"#;
    const VITEST_TYPECHECK_DEFAULT: &str =
        "export default { test: { typecheck: { enabled: true } } };";
    const VITEST_NO_TEST: &str = "export default { plugins: [] }; // test-prop";
    const VITEST_CONST: &str = r#"
const config = { test: { include: ["e2e/**/*.test-e2e.ts"] } } satisfies UserConfig;
export default config;
"#;
    // Not statically readable: fall back to the text match.
    const VITEST_SPREAD: &str = r#"
import base from "./base";
export default { ...base, test: { include: [...base.include, "src/**/*.test-prop.ts"] } };
"#;
    const VITEST_FN: &str =
        r#"export default defineConfig(() => ({ test: { include: ["src/**/*.test-prop.ts"] } }));"#;
    const VITEST_MERGE: &str = r#"export default mergeConfig(vite, defineConfig({ test: { include: ["only/*.test-prop.ts"] } }));"#;
    const VITEST_ROOT: &str =
        r#"export default { test: { root: "pkg", include: ["src/*.test-prop.ts"] } };"#;
    const VITEST_DIR: &str =
        r#"export default { test: { dir: "src", include: ["unit/*.test-prop.ts"] } };"#;
    const VITEST_MUTATED: &str = r#"
const config = { test: { include: ["src/*.test-prop.ts"] } };
config.test.include.push("other/*.test-prop.ts");
export default config;
"#;
    const VITEST_BAD_GLOB: &str =
        r#"export default { test: { include: ["src/!(x).test-prop.ts"] } };"#;
    const WORKSPACE: &str = r#"export default defineWorkspace(["packages/*", { test: { include: ["tools/**/*.test-int.ts"] } }]);"#;
    const WORKSPACE_JSON: &str =
        r#"["packages/*", { "test": { "include": ["tools/**/*.test-int.ts"] } }]"#;
    const WORKSPACE_OTHER_FILE: &str = r#"export default ["./vitest.unit.config.ts"]; // test-int"#;
    const JEST: &str =
        r#"module.exports = { testMatch: ["<rootDir>/src/**/*.test-int.ts", "!**/skip/**"] };"#;
    const JEST_DEFAULT: &str = "module.exports = { verbose: true }; // test-int";
    const JEST_REGEX: &str = r#"module.exports = { testRegex: "\\.test-int\\.ts$" };"#;
    const JEST_TS: &str = r#"
import type { Config } from "jest";
const config: Config = { testMatch: ["**/it/**/*.test-int.ts"] };
export default config;
"#;
    const PKG_JEST: &str = r#"{ "jest": { "testMatch": ["**/src/**/*.test-int.ts"] } }"#;
    const PKG_SCRIPTS: &str = r#"{ "scripts": { "test": "jest --testMatch '**/*.test-int.ts'" } }"#;
    const PKG_NAME: &str = r#"{ "name": "test-int-tools" }"#;
    const PKG_BROKEN: &str = r#"{ "name": "x", test-int"#;

    // (config file, text, file relative to the config's dir, marker, selected)
    let cases: &[(&str, &str, &str, &str, bool)] = &[
        (
            "vitest.config.ts",
            VITEST_PROJECTS,
            "src/a.test-d.ts",
            "d",
            true,
        ),
        (
            "vitest.config.ts",
            VITEST_PROJECTS,
            "bench/a.test-d.ts",
            "d",
            false,
        ),
        (
            "vitest.config.ts",
            VITEST_PROJECTS,
            "src/a.test-prop.ts",
            "prop",
            true,
        ),
        (
            "vitest.config.ts",
            VITEST_PROJECTS,
            "src/legacy/a.test-prop.ts",
            "prop",
            false,
        ),
        (
            "vitest.config.ts",
            VITEST_PROJECTS,
            "src/a.test-helpers.ts",
            "helpers",
            false,
        ),
        (
            "vite.config.ts",
            VITEST_TYPECHECK_DEFAULT,
            "x/a.spec-d.tsx",
            "d",
            true,
        ),
        (
            "vite.config.ts",
            VITEST_TYPECHECK_DEFAULT,
            "x/a.test-prop.ts",
            "prop",
            false,
        ),
        (
            "vitest.config.ts",
            VITEST_NO_TEST,
            "a.test-prop.ts",
            "prop",
            false,
        ),
        (
            "vitest.config.mts",
            VITEST_CONST,
            "e2e/a/b.test-e2e.ts",
            "e2e",
            true,
        ),
        (
            "vitest.config.mts",
            VITEST_CONST,
            "src/b.test-e2e.ts",
            "e2e",
            false,
        ),
        (
            "vitest.config.ts",
            VITEST_SPREAD,
            "anywhere/a.test-prop.ts",
            "prop",
            true,
        ),
        (
            "vitest.config.ts",
            VITEST_FN,
            "anywhere/a.test-prop.ts",
            "prop",
            true,
        ),
        (
            "vitest.config.ts",
            VITEST_MERGE,
            "anywhere/a.test-prop.ts",
            "prop",
            true,
        ),
        (
            "vitest.config.ts",
            VITEST_ROOT,
            "anywhere/a.test-prop.ts",
            "prop",
            true,
        ),
        (
            "vitest.config.ts",
            VITEST_DIR,
            "src/unit/a.test-prop.ts",
            "prop",
            true,
        ),
        (
            "vitest.config.ts",
            VITEST_MUTATED,
            "other/a.test-prop.ts",
            "prop",
            true,
        ),
        (
            "vitest.config.ts",
            VITEST_BAD_GLOB,
            "src/a.test-prop.ts",
            "prop",
            true,
        ),
        (
            "vitest.config.ts",
            VITEST_BAD_GLOB,
            "src/a.test-d.ts",
            "d",
            false,
        ),
        (
            "vitest.workspace.ts",
            WORKSPACE,
            "tools/x/a.test-int.ts",
            "int",
            true,
        ),
        (
            "vitest.workspace.ts",
            WORKSPACE,
            "src/a.test-int.ts",
            "int",
            false,
        ),
        (
            "vitest.workspace.json",
            WORKSPACE_JSON,
            "tools/a.test-int.ts",
            "int",
            true,
        ),
        (
            "vitest.workspace.json",
            WORKSPACE_JSON,
            "src/a.test-int.ts",
            "int",
            false,
        ),
        (
            "vitest.workspace.ts",
            WORKSPACE_OTHER_FILE,
            "src/a.test-int.ts",
            "int",
            true,
        ),
        ("jest.config.js", JEST, "src/x/a.test-int.ts", "int", true),
        (
            "jest.config.js",
            JEST,
            "src/skip/a.test-int.ts",
            "int",
            true,
        ),
        ("jest.config.js", JEST, "lib/a.test-int.ts", "int", false),
        (
            "jest.config.js",
            JEST_DEFAULT,
            "src/a.test-int.ts",
            "int",
            false,
        ),
        (
            "jest.config.js",
            JEST_REGEX,
            "lib/a.test-int.ts",
            "int",
            true,
        ),
        (
            "jest.config.ts",
            JEST_TS,
            "pkg/it/a.test-int.ts",
            "int",
            true,
        ),
        ("jest.config.ts", JEST_TS, "pkg/a.test-int.ts", "int", false),
        ("package.json", PKG_JEST, "src/a.test-int.ts", "int", true),
        ("package.json", PKG_JEST, "lib/a.test-int.ts", "int", false),
        (
            "package.json",
            PKG_SCRIPTS,
            "lib/a.test-int.ts",
            "int",
            true,
        ),
        ("package.json", PKG_NAME, "lib/a.test-int.ts", "int", false),
        ("package.json", PKG_BROKEN, "lib/a.test-int.ts", "int", true),
    ];
    for (name, text, rel, suffix, want) in cases {
        assert_eq!(
            super::ecma::config_selects(name, text, rel, suffix, &|_| None, &|_| Vec::new()),
            *want,
            "{name} selects {rel}"
        );
    }
}

#[test]
fn runner_configs_select_plain_files_only_by_globs_they_read() {
    const VITEST: &str = r#"
import { defineConfig } from "vitest/config";
export default defineConfig({
  test: { include: ["test/**/*.ts", "spec/*.{js,ts}"], exclude: ["test/fixtures/**"] },
});
"#;
    const VITEST_DEFAULT: &str = "export default { test: { globals: true } };";
    const VITEST_PROJECTS: &str = r#"export default {
  test: { projects: [{ test: { include: ["e2e/**/*.ts"] } }, { test: { include: ["unit/*.ts"], typecheck: { include: ["types/*.ts"] } } }] },
};"#;
    // Unreadable configs: no text fallback for plain files.
    const VITEST_SPREAD: &str =
        r#"export default { ...base, test: { include: ["test/**/*.ts"] } };"#;
    const VITEST_ROOT: &str =
        r#"export default { test: { root: "pkg", include: ["test/**/*.ts"] } };"#;
    const WORKSPACE_JSON: &str = r#"["packages/*", { "test": { "include": ["tools/**/*.ts"] } }]"#;
    const JEST: &str = r#"module.exports = { testMatch: ["<rootDir>/checks/**/*.js"] };"#;
    const JEST_DEFAULT: &str = "module.exports = { verbose: true };";
    const JEST_REGEX: &str = r#"module.exports = { testRegex: "checks/.*\\.js$" };"#;
    const PKG_JEST: &str = r#"{ "jest": { "testMatch": ["**/checks/*.js"] } }"#;
    const PKG_SCRIPTS: &str = r#"{ "scripts": { "test": "vitest --include 'test/**/*.ts'" } }"#;

    // (config file, text, file relative to the config's dir, selected)
    let cases: &[(&str, &str, &str, bool)] = &[
        ("vitest.config.ts", VITEST, "test/a.ts", true),
        ("vitest.config.ts", VITEST, "test/deep/b.ts", true),
        ("vitest.config.ts", VITEST, "spec/c.js", true),
        ("vitest.config.ts", VITEST, "spec/deep/c.js", false),
        ("vitest.config.ts", VITEST, "test/fixtures/data.ts", false),
        ("vitest.config.ts", VITEST, "src/a.ts", false),
        ("vitest.config.ts", VITEST, "test/a.js", false),
        ("vite.config.ts", VITEST_DEFAULT, "test/a.ts", false),
        ("vite.config.ts", VITEST_DEFAULT, "src/a.ts", false),
        ("vitest.config.ts", VITEST_PROJECTS, "e2e/x/a.ts", true),
        ("vitest.config.ts", VITEST_PROJECTS, "unit/a.ts", true),
        ("vitest.config.ts", VITEST_PROJECTS, "types/a.ts", true),
        ("vitest.config.ts", VITEST_PROJECTS, "src/a.ts", false),
        ("vitest.config.ts", VITEST_SPREAD, "test/a.ts", false),
        ("vitest.config.ts", VITEST_ROOT, "test/a.ts", false),
        ("vitest.workspace.json", WORKSPACE_JSON, "tools/a.ts", true),
        ("vitest.workspace.json", WORKSPACE_JSON, "src/a.ts", false),
        ("jest.config.js", JEST, "checks/a.js", true),
        ("jest.config.js", JEST, "checks/x/a.js", true),
        ("jest.config.js", JEST, "src/a.js", false),
        // Jest's default `testMatch` names a file called `test.js`.
        ("jest.config.js", JEST_DEFAULT, "src/test.js", true),
        ("jest.config.js", JEST_DEFAULT, "src/a.js", false),
        ("jest.config.js", JEST_REGEX, "checks/a.js", false),
        ("package.json", PKG_JEST, "checks/a.js", true),
        ("package.json", PKG_JEST, "src/a.js", false),
        ("package.json", PKG_SCRIPTS, "test/a.ts", false),
    ];
    for (name, text, rel, want) in cases {
        assert_eq!(
            super::ecma::config_names_plain(name, text, rel),
            *want,
            "{name} names {rel}"
        );
    }
}

#[test]
fn unknown_paths_are_unmapped() {
    let map = map("ts");
    let sel = map.affected(&[
        ChangedEntity::file("package.json"),
        ChangedEntity::file("./src/gone.ts"),
        ChangedEntity::entity("src/math.ts", "mul"),
    ]);
    assert_eq!(sel.unmapped, ["package.json", "src/gone.ts"]);
    assert_eq!(sel.tests.len(), 1);
}

/// A data file stays unmapped even when a test spells its path. One literal
/// reader doesn't rule out others: in this repo `embedding_docs.rs` is the only
/// test that spells `schemas/merge.schema.json`, yet `json_schemas.rs` reads it
/// too, through `read_dir("schemas")`. Selecting only the literal reader would
/// skip that second test, so the map must ask for a full run.
#[test]
fn data_file_with_a_literal_reader_still_needs_a_full_run() {
    let repo = Scratch::new(
        "data-literal",
        &[
            ("schemas/a.json", "{}\n"),
            ("app.py", "def f():\n    return 1\n"),
            (
                "tests/test_literal.py",
                "def test_literal():\n    assert open(\"schemas/a.json\").read()\n",
            ),
            (
                "tests/test_walk.py",
                "from pathlib import Path\n\n\ndef test_walk():\n    for p in Path(\"schemas\").iterdir():\n        assert p.read_text()\n",
            ),
            (
                "tests/test_computed.py",
                "def test_computed():\n    for name in [\"a\"]:\n        assert open(f\"schemas/{name}.json\").read()\n",
            ),
            (
                "tests/test_app.py",
                "from app import f\n\n\ndef test_f():\n    assert f() == 1\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();

    let data = ChangedEntity::file("schemas/a.json");
    let sel = map.affected(std::slice::from_ref(&data));
    assert_eq!(sel.unmapped, ["schemas/a.json"]);

    // A mapped change beside it must not hide the unmapped one.
    let sel = map.affected(&[data, ChangedEntity::entity("app.py", "f")]);
    assert_eq!(sel.unmapped, ["schemas/a.json"]);
    assert!(sel.tests.iter().any(|t| t.path == "tests/test_app.py"));

    // The full run covers every reader, however it finds the file.
    let all: Vec<String> = map.tests().into_iter().map(|t| t.path).collect();
    for reader in [
        "tests/test_literal.py",
        "tests/test_walk.py",
        "tests/test_computed.py",
    ] {
        assert!(all.iter().any(|t| t == reader), "{reader} not in {all:?}");
    }
}

#[test]
fn data_file_without_a_known_reader_needs_a_full_run() {
    let repo = Scratch::new(
        "data-orphan",
        &[
            ("data/orphan.json", "{}\n"),
            (
                "tests/test_other.py",
                "def test_other():\n    assert True\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    for (changed, want) in [
        ("data/orphan.json", "data/orphan.json"),
        ("./data/orphan.json", "data/orphan.json"),
        // Not on disk: a deleted data file.
        ("data/deleted.json", "data/deleted.json"),
    ] {
        let sel = map.affected(&[ChangedEntity::file(changed)]);
        assert_eq!(sel.unmapped, [want], "changed {changed}");
    }
}

#[test]
fn deleted_entity_counts_as_whole_file_change() {
    let map = map("ts");
    let gone = selected(&map, &[ChangedEntity::entity("src/greet.ts", "removed")]);
    assert_eq!(gone, ["src/__tests__/greet.ts"]);
}

#[test]
fn top_symbol_maps_members_and_module_code() {
    let cases: &[(Option<EntityKind>, &str, &str)] = &[
        (None, "add", "add"),
        (None, "Calc.sum", "Calc"),
        (None, "Calc.get x", "Calc"),
        (None, "f#2", "f"),
        (None, "^|add", MODULE),
        (None, "import", MODULE),
        (Some(EntityKind::Interstitial), "x", MODULE),
        (Some(EntityKind::Import), "x", MODULE),
        (Some(EntityKind::Method), "T.M", "T"),
    ];
    for (kind, name, want) in cases {
        assert_eq!(top_symbol(*kind, name), *want, "{name}");
    }
}

#[test]
fn diff_entities_reports_changed_added_and_deleted() {
    let old = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
    let new = "def a():\n    return 1\n\n\ndef b():\n    return 3\n\n\ndef c():\n    pass\n";
    let got = diff_entities("m.py", old, new);
    assert_eq!(
        got,
        [
            ChangedEntity::entity("m.py", "b"),
            ChangedEntity::entity("m.py", "c")
        ]
    );
    // Top-level code changed: the whole file.
    let got = diff_entities("m.py", old, &format!("import os\n{old}"));
    assert_eq!(got, [ChangedEntity::file("m.py")]);
    // Unparseable or unsupported: the whole file.
    assert_eq!(
        diff_entities("m.py", old, "def (:\n"),
        [ChangedEntity::file("m.py")]
    );
    assert_eq!(
        diff_entities("x.txt", "a", "b"),
        [ChangedEntity::file("x.txt")]
    );
    assert!(diff_entities("m.py", old, old).is_empty());
}

#[test]
fn diff_entities_widens_when_a_python_entity_stops_running_code_on_import() {
    // The old `hello` registered a route when its module loaded; the new
    // one doesn't, and the new scan can't tell: the whole file.
    let head = "from dataclasses import dataclass\nfrom .registry import register, route\n\n\n";
    // `None`: the whole file; `Some(name)`: that entity.
    let cases: &[(&str, &str, Option<&str>)] = &[
        (
            "@route(\"/hello\")\ndef hello():\n    return 1\n",
            "def hello():\n    return 1\n",
            None,
        ),
        ("JSON = register(\"json\")\n", "JSON = None\n", None),
        (
            "@route(\"/hello\")\ndef hello():\n    return 1\n",
            "hello = 1\n",
            None,
        ),
        // Still running code, or never did: the graph knows from the new
        // scan (`FileScan::load_symbols`).
        (
            "@route(\"/hello\")\ndef hello():\n    return 1\n",
            "@route(\"/hi\")\ndef hello():\n    return 1\n",
            Some("hello"),
        ),
        (
            "def hello():\n    return 1\n",
            "@route(\"/hello\")\ndef hello():\n    return 1\n",
            Some("hello"),
        ),
        (
            "@dataclass\nclass A:\n    x: int = 1\n",
            "class A:\n    x: int = 1\n",
            Some("A"),
        ),
    ];
    for (old, new, want) in cases {
        let got = diff_entities("m.py", &format!("{head}{old}"), &format!("{head}{new}"));
        let want = match want {
            None => ChangedEntity::file("m.py"),
            Some(name) => ChangedEntity::entity("m.py", *name),
        };
        assert_eq!(got, [want], "{old} -> {new}");
    }
}

/// A scratch repo under the system temp dir, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str, files: &[(&str, &str)]) -> Scratch {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("yonk-verify-{name}-{}-{nanos}", std::process::id()));
        for (path, text) in files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn unparseable_file_is_one_opaque_unit() {
    let repo = Scratch::new(
        "opaque",
        &[
            ("lib.ts", "export function f( {\n"),
            ("ok.ts", "export function g() { return 1; }\n"),
            (
                "a.test.ts",
                "import { f } from './lib';\ntest('f', () => f());\n",
            ),
            (
                "b.test.ts",
                "import { g } from './ok';\ntest('g', () => g());\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("lib.ts", "f")]),
        ["a.test.ts"]
    );
    assert_eq!(
        selected(&map, &[ChangedEntity::file("lib.ts")]),
        ["a.test.ts"]
    );
}

#[test]
fn jest_is_the_default_js_runner() {
    let repo = Scratch::new(
        "jest",
        &[
            (
                "package.json",
                "{ \"devDependencies\": { \"jest\": \"29\" } }",
            ),
            ("a.test.js", "test('a', () => {});\n"),
            ("sub/package.json", "{ \"name\": \"sub\" }"),
            ("sub/b.test.js", "test('b', () => {});\n"),
            ("other/c.test.js", "test('c', () => {});\n"),
        ],
    );
    let tests = TestMap::build(&repo.0, None).unwrap().tests();
    assert!(
        tests.iter().all(|t| t.framework == Framework::Jest),
        "{tests:?}"
    );
    assert_eq!(tests.len(), 3);
}

#[test]
fn skips_dependency_and_hidden_dirs() {
    let repo = Scratch::new(
        "skip",
        &[
            ("node_modules/x/a.test.js", "test('x', () => {});\n"),
            (".hidden/b.test.js", "test('x', () => {});\n"),
            ("c.test.js", "test('x', () => {});\n"),
        ],
    );
    let tests = TestMap::build(&repo.0, None).unwrap().tests();
    assert_eq!(tests.len(), 1);
    assert_eq!(tests[0].path, "c.test.js");
}

#[test]
fn cache_version_is_a_fingerprint_and_other_versions_load_empty() {
    let (pkg, hash) = cache::VERSION.rsplit_once('-').expect("<pkg>-<hash>");
    assert_eq!(pkg, env!("CARGO_PKG_VERSION"));
    assert!(hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()));

    let dir = std::env::temp_dir().join(format!("yonk-cache-version-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cache.json");
    for old in ["34", "\"other\""] {
        std::fs::write(&file, format!("{{\"version\":{old},\"entries\":{{}}}}")).unwrap();
        assert!(cache::load(&file).is_empty());
    }
    let entries = HashMap::from([("k".to_string(), None)]);
    cache::save(&file, entries, HashMap::new()).unwrap();
    assert_eq!(cache::load(&file).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cache_is_reused_and_survives_corruption() {
    let repo = Scratch::new(
        "cache",
        &[
            ("m.py", "def f():\n    return 1\n"),
            (
                "test_m.py",
                "from m import f\n\n\ndef test_f():\n    assert f()\n",
            ),
        ],
    );
    let cache_file = cache_path(&repo.0.join(".git"));
    let first = TestMap::build(&repo.0, Some(&cache_file)).unwrap();
    assert!(cache_file.is_file());
    let cached = cache::load(&cache_file);
    assert_eq!(cached.len(), 2);
    // A cached build gives the same answer.
    let second = TestMap::build(&repo.0, Some(&cache_file)).unwrap();
    let change = [ChangedEntity::entity("m.py", "f")];
    assert_eq!(selected(&first, &change), ["test_m.py"]);
    assert_eq!(selected(&second, &change), ["test_m.py"]);

    // A poisoned entry for the current content proves the cache is read.
    let key = cache::key(Language::Python, b"def f():\n    return 1\n");
    let mut poisoned = cached.clone();
    poisoned.insert(key, None);
    cache::save(&cache_file, poisoned, HashMap::new()).unwrap();
    let third = TestMap::build(&repo.0, Some(&cache_file)).unwrap();
    // `m.py` is now opaque: a change to it still reaches the test.
    assert_eq!(selected(&third, &change), ["test_m.py"]);
    assert!(third
        .files
        .iter()
        .any(|f| f.path == "m.py" && f.scan.is_none()));

    // Corrupt cache: ignored and rewritten.
    std::fs::write(&cache_file, "{not json").unwrap();
    let fourth = TestMap::build(&repo.0, Some(&cache_file)).unwrap();
    assert_eq!(selected(&fourth, &change), ["test_m.py"]);
    assert_eq!(cache::load(&cache_file).len(), 2);
}

#[test]
fn imported_literal_key_resolution_widens_when_evidence_is_not_unique() {
    const MODEL: &str = "export class C {\n  static make() { return new C(); }\n  get hours() { return 1; }\n  get days() { return 2; }\n}\n";
    const READ_TEST: &str = "import { C } from './model.js';\nimport { read } from './caller.js';\ntest('read', () => { read(C.make(), 'hour'); });\n";
    const UNRELATED_TEST: &str =
        "import { C } from './model.js';\ntest('days', () => { C.make().days; });\n";
    const LITERAL: &str = "export function normalizeUnit(u: string): string { return u === 'minute' ? 'minutes' : 'hours'; }\n";
    const DYNAMIC: &str =
        "export function normalizeUnit(u: string): string { return u.toLowerCase(); }\n";
    // `(case, caller imports, extra files, whether `read` stays wide)`.
    type Case<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)], bool);
    let cases: &[Case] = &[
        ("literal control", "import { normalizeUnit } from './util.js';", &[("util.ts", LITERAL)], false),
        (
            "escaped string has no exact member mention",
            "import { normalizeUnit } from './util.js';",
            &[("util.ts", r"export function normalizeUnit() { return '\u0068ours'; }")],
            true,
        ),
        (
            "dollar-prefixed string has no exact member mention",
            "import { normalizeUnit } from './util.js';",
            &[("util.ts", "export function normalizeUnit() { return '$hours'; }")],
            true,
        ),
        (
            "unique star re-export",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("util.ts", LITERAL),
                ("barrel.ts", "export * from './util.js';\n"),
            ],
            false,
        ),
        (
            "named value re-export shadows a star export",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("literal.ts", LITERAL),
                ("dynamic.ts", DYNAMIC),
                ("barrel.ts", "export { normalizeUnit } from './literal.js';\nexport * from './dynamic.js';\n"),
            ],
            false,
        ),
        (
            "private literal declaration cannot certify a star export",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("dynamic.ts", DYNAMIC),
                ("barrel.ts", "function normalizeUnit(u: string): string { return 'hours'; }\nexport * from './dynamic.js';\n"),
            ],
            true,
        ),
        (
            "ordinary import inside a barrel does not suppress its star export",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("literal.ts", LITERAL),
                ("dynamic.ts", DYNAMIC),
                ("barrel.ts", "import { normalizeUnit } from './literal.js';\nexport * from './dynamic.js';\n"),
            ],
            true,
        ),
        (
            "type-only named re-export does not shadow a value star",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("literal.ts", LITERAL),
                ("dynamic.ts", DYNAMIC),
                ("barrel.ts", "export type { normalizeUnit } from './literal.js';\nexport * from './dynamic.js';\n"),
            ],
            true,
        ),
        (
            "inline type-only re-export does not shadow a value star",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("literal.ts", LITERAL),
                ("dynamic.ts", DYNAMIC),
                ("barrel.ts", "export { type normalizeUnit } from './literal.js';\nexport * from './dynamic.js';\n"),
            ],
            true,
        ),
        (
            "type-only star re-export is no value export",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("literal.ts", LITERAL),
                ("barrel.ts", "export type * from './literal.js';\n"),
            ],
            true,
        ),
        (
            "nonliteral helper",
            "import { normalizeUnit } from './util.js';",
            &[("util.ts", DYNAMIC)],
            true,
        ),
        ("missing import", "import { normalizeUnit } from './missing.js';", &[], true),
        (
            "opaque helper module",
            "import { normalizeUnit } from './util.js';",
            &[("util.ts", "export function normalizeUnit( {\n")],
            true,
        ),
        (
            "an unresolved star beside one resolved helper is incomplete",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("util.ts", LITERAL),
                ("barrel.ts", "export * from './util.js';\nexport * from './missing.js';\n"),
            ],
            true,
        ),
        (
            "ambiguous star re-exports of same-named literal functions",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("a.ts", LITERAL),
                ("b.ts", LITERAL),
                ("barrel.ts", "export * from './a.js';\nexport * from './b.js';\n"),
            ],
            true,
        ),
        (
            "ambiguous explicit re-exports",
            "import { normalizeUnit } from './barrel.js';",
            &[
                ("a.ts", LITERAL),
                ("b.ts", LITERAL),
                ("barrel.ts", "export { normalizeUnit } from './a.js';\nexport { normalizeUnit } from './b.js';\n"),
            ],
            true,
        ),
        (
            "every compound callee must resolve",
            "import { normalizeUnit } from './util.js';\nimport { missing } from './missing.js';",
            &[("util.ts", LITERAL)],
            true,
        ),
        (
            "cyclic re-exports cannot prove the helper",
            "import { normalizeUnit } from './a.js';",
            &[
                ("a.ts", "export * from './b.js';\n"),
                ("b.ts", "export * from './a.js';\n"),
            ],
            true,
        ),
        (
            "a cycle beside one resolved helper is still incomplete",
            "import { normalizeUnit } from './a.js';",
            &[
                ("util.ts", LITERAL),
                ("a.ts", "export * from './util.js';\nexport * from './b.js';\n"),
                ("b.ts", "export * from './a.js';\n"),
            ],
            true,
        ),
    ];
    for (what, imports, extra, wide) in cases {
        let repo = Scratch::new(&format!("imported-keys-{what}"), &[]);
        let caller = if what == &"every compound callee must resolve" {
            format!("{imports}\nexport function read(d: any, u: string, flag: boolean) {{ return d[flag ? normalizeUnit(u) : missing(u)]; }}\n")
        } else {
            format!("{imports}\nexport function read(d: any, u: string) {{ return d[normalizeUnit(u)]; }}\n")
        };
        let mut files = vec![
            ("model.ts", MODEL),
            ("caller.ts", caller.as_str()),
            ("read.test.ts", READ_TEST),
            ("unrelated.test.ts", UNRELATED_TEST),
        ];
        files.extend_from_slice(extra);
        for (path, text) in files {
            let full = repo.0.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }
        let map = TestMap::build(&repo.0, None).unwrap();
        let got = selected(&map, &[ChangedEntity::entity("model.ts", "C.get days")]);
        let want: Vec<&str> = if *wide {
            vec!["read.test.ts", "unrelated.test.ts"]
        } else {
            vec!["unrelated.test.ts"]
        };
        assert_eq!(got, want, "{what}");
    }
}

#[test]
fn failed_imported_own_class_key_widens_only_that_class_family() {
    let repo = Scratch::new(
        "imported-key-own-class",
        &[
            (
                "util.ts",
                "export function normalizeUnit(u: string): string { return u.toLowerCase(); }\n",
            ),
            (
                "model.ts",
                "import { normalizeUnit } from './util.js';\nexport class C {\n  static make() { return new C(); }\n  value(u: string) { return this[normalizeUnit(u)]; }\n  get days() { return 1; }\n}\nexport class D {\n  static make() { return new D(); }\n  get days() { return 2; }\n}\n",
            ),
            (
                "c.test.ts",
                "import { C, D } from './model.js';\ntest('c', () => { C.make().value('day'); D.make(); });\n",
            ),
            (
                "d.test.ts",
                "import { D } from './model.js';\ntest('d', () => { D.make().days; });\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    // c.test reaches D as well, so a global ANY_MEMBER would incorrectly
    // select it for D.days. The failed lookup must fall back to *C.
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("model.ts", "D.get days")]),
        ["d.test.ts"]
    );
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("model.ts", "C.get days")]),
        ["c.test.ts"]
    );
}

#[test]
fn warm_cache_rechecks_imported_literal_evidence_when_only_the_helper_changes() {
    const MODEL: &str = "export class C {\n  static make() { return new C(); }\n  get hours() { return 1; }\n  get days() { return 2; }\n}\n";
    const CALLER: &str = "import { normalizeUnit } from './util.js';\nexport function read(d: any, u: string) { return d[normalizeUnit(u)]; }\n";
    let repo = Scratch::new(
        "imported-key-cache",
        &[
            ("model.ts", MODEL),
            ("caller.ts", CALLER),
            (
                "util.ts",
                "export function normalizeUnit(u: string): string { return 'hours'; }\n",
            ),
            (
                "read.test.ts",
                "import { C } from './model.js';\nimport { read } from './caller.js';\ntest('read', () => { read(C.make(), 'hour'); });\n",
            ),
            (
                "unrelated.test.ts",
                "import { C } from './model.js';\ntest('days', () => { C.make().days; });\n",
            ),
        ],
    );
    let cache_file = repo.0.join("cache.json");
    let first = TestMap::build(&repo.0, Some(&cache_file)).unwrap();
    let days = [ChangedEntity::entity("model.ts", "C.get days")];
    // The cached caller defers its lookup; the helper returns only hours.
    assert_eq!(selected(&first, &days), ["unrelated.test.ts"]);

    // Only the defining file changes. The caller's warm cached scan is now
    // combined with a new scan that no longer proves literal returns.
    std::fs::write(
        repo.0.join("util.ts"),
        "export function normalizeUnit(u: string): string { return u.toLowerCase(); }\n",
    )
    .unwrap();
    let second = TestMap::build(&repo.0, Some(&cache_file)).unwrap();
    assert_eq!(
        selected(&second, &days),
        ["read.test.ts", "unrelated.test.ts"]
    );
}

#[test]
fn import_cycles_and_reexport_loops_terminate() {
    let repo = Scratch::new(
        "cycle",
        &[
            (
                "a.ts",
                "export * from './b';\nexport function fa() { return 1; }\n",
            ),
            (
                "b.ts",
                "export * from './a';\nexport { nope as alias } from './a';\n",
            ),
            (
                "x.test.ts",
                "import { fa, missing } from './b';\ntest('x', () => fa());\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("a.ts", "fa")]),
        ["x.test.ts"]
    );
}

#[test]
fn go_resolves_nested_modules_and_dot_imports() {
    let repo = Scratch::new(
        "gomod",
        &[
            ("svc/go.mod", "module example.com/svc\n"),
            ("svc/util/u.go", "package util\n\nfunc Helper() int { return 1 }\n\nfunc Other() int { return 2 }\n"),
            (
                "svc/app/app_test.go",
                "package app\n\nimport (\n\t\"testing\"\n\t. \"example.com/svc/util\"\n)\n\nfunc TestX(t *testing.T) { _ = Helper() }\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("svc/util/u.go", "Helper")]),
        ["svc/app/app_test.go"]
    );
    assert!(selected(&map, &[ChangedEntity::entity("svc/util/u.go", "Other")]).is_empty());
}

#[test]
fn export_lists_are_not_uses() {
    let repo = Scratch::new(
        "exportlist",
        &[
            (
                "m.ts",
                "function a() { return 1; }\nfunction b() { return 2; }\nexport { a, b as bee };\n",
            ),
            (
                "a.test.ts",
                "import { a } from './m';\ntest('a', () => a());\n",
            ),
            (
                "b.test.ts",
                "import { bee } from './m';\ntest('b', () => bee());\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("m.ts", "a")]),
        ["a.test.ts"]
    );
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("m.ts", "b")]),
        ["b.test.ts"]
    );
}

#[test]
fn languages_without_test_map_support_are_unmapped() {
    // The test-build-only `toy` pack has an entity-merge pack but no
    // test-map support: its files must be reported as unmapped, never
    // silently mapped to no tests.
    let repo = Scratch::new(
        "toy",
        &[
            ("src/a.toy", "def f():\n    return 1\n"),
            ("src/test_a.toy", "def t():\n    f()\n"),
            ("a.ts", "export function f() { return 1; }\n"),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    let sel = map.affected(&[ChangedEntity::entity("src/a.toy", "f")]);
    assert!(sel.tests.is_empty());
    assert_eq!(sel.unmapped, ["src/a.toy"]);
}

#[test]
fn go_blank_identifier_is_not_a_reference() {
    // Bead yonk-69np: every `var _ I = &T{}` shares the symbol `_`, and a
    // `for _, c := range` or `_ = f()` used to depend on all of them.
    let repo = Scratch::new(
        "goblank",
        &[
            ("go.mod", "module example.com/mw\n"),
            (
                "w.go",
                "package mw\n\nimport \"io\"\n\ntype fancy struct{}\n\nfunc (f *fancy) Read(p []byte) (int, error) { return 0, nil }\n\nvar _ io.Reader = &fancy{}\n\nfunc Wrap() io.Reader { return &fancy{} }\n",
            ),
            ("a.go", "package mw\n\nfunc Auth() int { return 1 }\n"),
            (
                "a_test.go",
                "package mw\n\nimport \"testing\"\n\nfunc TestAuth(t *testing.T) {\n\tfor _, c := range []int{1} {\n\t\t_ = c\n\t}\n\t_ = Auth()\n}\n",
            ),
            (
                "w_test.go",
                "package mw\n\nimport \"testing\"\n\nfunc TestWrap(t *testing.T) { _ = Wrap() }\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    // (changed file, entity, expected tests)
    let cases: &[(&str, &str, &[&str])] = &[
        ("w.go", "fancy.Read", &["w_test.go"]),
        ("w.go", "Wrap", &["w_test.go"]),
        ("a.go", "Auth", &["a_test.go"]),
        // `var _ = ...` and `init` run at package init and `TestMain` wraps
        // every test, named or not: the whole package, also when deleted.
        ("w.go", "_", &["a_test.go", "w_test.go"]),
        ("a.go", "init", &["a_test.go", "w_test.go"]),
        ("a_test.go", "TestMain", &["a_test.go", "w_test.go"]),
    ];
    for (path, entity, want) in cases {
        assert_eq!(
            selected(&map, &[ChangedEntity::entity(*path, *entity)]),
            want.to_vec(),
            "{path} {entity}"
        );
    }
    // The whole file still reaches every test of the package.
    assert_eq!(
        selected(&map, &[ChangedEntity::file("w.go")]),
        ["a_test.go", "w_test.go"]
    );
}

#[test]
fn go_deleted_symbol_selects_the_files_that_mention_it() {
    // Go spells every use of a package-level name, so a deleted symbol
    // reaches the symbols that mention it, not the whole package.
    let repo = Scratch::new(
        "godeleted",
        &[
            ("go.mod", "module example.com/m\n"),
            ("a.go", "package m\n\nfunc Kept() int { return 1 }\n"),
            ("b.go", "package m\n\nfunc caller() int { return gone() }\n"),
            (
                "b_test.go",
                "package m\n\nimport \"testing\"\n\nfunc TestCaller(t *testing.T) { _ = caller() }\n",
            ),
            (
                "k_test.go",
                "package m\n\nimport \"testing\"\n\nfunc TestKept(t *testing.T) { _ = Kept() }\n",
            ),
            (
                "sub/s_test.go",
                "package sub\n\nimport (\n\t\"testing\"\n\tm \"example.com/m\"\n)\n\nfunc TestGone(t *testing.T) {\n\t_ = m.Kept()\n\t_ = m.Gone\n}\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    // (deleted entity, expected tests)
    let cases: &[(&str, &[&str])] = &[
        ("gone", &["b_test.go"]),
        ("Gone", &["sub/s_test.go"]),
        ("nobody", &[]),
        ("Kept", &["k_test.go", "sub/s_test.go"]),
    ];
    for (entity, want) in cases {
        assert_eq!(
            selected(&map, &[ChangedEntity::entity("a.go", *entity)]),
            want.to_vec(),
            "{entity}"
        );
    }

    // A file that doesn't scan may mention anything: its package runs.
    let repo = Scratch::new(
        "godeletedbad",
        &[
            ("go.mod", "module example.com/m\n"),
            ("a.go", "package m\n\nfunc Kept() int { return 1 }\n"),
            ("bad_test.go", "package m\n\nfunc TestBad(t *testing.T) {\n"),
            (
                "k_test.go",
                "package m\n\nimport \"testing\"\n\nfunc TestKept(t *testing.T) { _ = Kept() }\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("a.go", "gone")]),
        ["bad_test.go", "k_test.go"]
    );
}

#[test]
fn deleted_symbol_outside_go_is_still_a_whole_file_change() {
    // Python and JS can look names up by string: no narrowing there.
    let map = map("py");
    let whole = selected(&map, &[ChangedEntity::file("app/core.py")]);
    let gone = selected(&map, &[ChangedEntity::entity("app/core.py", "removed_fn")]);
    assert!(!whole.is_empty());
    assert_eq!(gone, whole);
}

#[test]
fn diff_entities_narrows_go_import_only_changes() {
    let body = "\nfunc A() string { return strings.ToLower(\"x\") }\n\nfunc B() int { return 1 }\n\nfunc C() { _, _, _ = mime.ParseMediaType(\"\") }\n";
    let file = |imports: &str| format!("package p\n\nimport (\n{imports})\n{body}");
    let base = file("\t\"strings\"\n");
    let whole = vec![ChangedEntity::file("p.go")];
    let ents = |names: &[&str]| -> Vec<ChangedEntity> {
        names
            .iter()
            .map(|n| ChangedEntity::entity("p.go", *n))
            .collect()
    };
    // (new imports, expected changes)
    let cases: Vec<(&str, Vec<ChangedEntity>)> = vec![
        // Adding a standard library import: the symbols that use it.
        ("\t\"mime\"\n\t\"strings\"\n", ents(&["C"])),
        // Swapping a package under the same name.
        ("\tstrings \"bytes\"\n", ents(&["A"])),
        // An added import nothing uses doesn't compile: the whole file.
        ("\t\"strings\"\n\t\"math/rand/v2\"\n", whole.clone()),
        // Reordering changes nothing.
        ("\t\"strings\"\n", ents(&[])),
        // Packages whose `init` can change code that never names them,
        // dot and blank imports, and third-party packages: the whole file.
        ("\t\"strings\"\n\t_ \"image/png\"\n", whole.clone()),
        ("\t\"strings\"\n\t\"crypto/sha256\"\n", whole.clone()),
        ("\t\"strings\"\n\t. \"mime\"\n", whole.clone()),
        ("\t\"strings\"\n\t_ \"mime\"\n", whole.clone()),
        ("\t\"strings\"\n\t\"example.com/mime\"\n", whole.clone()),
        (
            "\t\"strings\"\n\tmime \"github.com/x/mime\"\n",
            whole.clone(),
        ),
        // A dotless local module (`module myapp`) is not the standard library.
        ("\t\"strings\"\n\tmime \"myapp/mime\"\n", whole.clone()),
    ];
    for (imports, want) in cases {
        assert_eq!(
            diff_entities("p.go", &base, &file(imports)),
            want,
            "{imports}"
        );
    }
    // An import change together with other top-level code: the whole file.
    assert_eq!(
        diff_entities(
            "p.go",
            &base,
            &format!("// top\n{}", file("\t\"mime\"\n\t\"strings\"\n"))
        ),
        whole
    );
    // Body and import changes together: both are reported.
    let both = file("\t\"mime\"\n\t\"strings\"\n").replace("return 1", "return 2");
    assert_eq!(diff_entities("p.go", &base, &both), ents(&["B", "C"]));
}

#[test]
fn diff_entities_parses_each_go_version_once() {
    // Bead yonk-io9j: an import-only Go diff reuses the two parses it split
    // into entities to find the imports' users, with the same results.
    let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
    let body = "\nfunc A() string { return strings.ToLower(\"x\") }\n\nfunc C() { _, _, _ = mime.ParseMediaType(\"\") }\n";
    let file = |imports: &str| format!("package p\n\nimport (\n{imports})\n{body}");
    let base = file("\t\"strings\"\n");
    // (new imports, expected changes): narrowed, and whole-file fallbacks.
    let cases: Vec<(&str, Vec<ChangedEntity>)> = vec![
        (
            "\t\"mime\"\n\t\"strings\"\n",
            vec![ChangedEntity::entity("p.go", "C")],
        ),
        (
            "\t\"strings\"\n\t_ \"image/png\"\n",
            vec![ChangedEntity::file("p.go")],
        ),
        (
            "\t\"strings\"\n\t\"math/rand/v2\"\n",
            vec![ChangedEntity::file("p.go")],
        ),
    ];
    for (imports, want) in cases {
        let new = file(imports);
        let before = parses();
        assert_eq!(diff_entities("p.go", &base, &new), want, "{imports}");
        assert_eq!(parses() - before, 2, "one parse per version: {imports}");
    }
}

#[test]
fn diff_entities_go_cgo_preamble_is_the_whole_file() {
    let file = |c: &str| {
        format!("package p\n\n// int f() {{ return {c}; }}\nimport \"C\"\n\nfunc A() int {{ return int(C.f()) }}\n")
    };
    assert_eq!(
        diff_entities("p.go", &file("1"), &file("2")),
        [ChangedEntity::file("p.go")]
    );
}

#[test]
fn std_package_name_skips_major_versions() {
    for (spec, want) in [
        ("math/rand/v2", "rand"),
        ("strings", "strings"),
        ("v2", "v2"),
    ] {
        assert_eq!(go::std_package_name(spec), want, "{spec}");
    }
}

#[test]
fn diff_entities_flags_deleted_plain_python_defs() {
    // (old source, deleted entity, whether it is flagged as a plain def)
    let cases: &[(&str, &str, bool)] = &[
        ("def gone(x, y=1) -> int:\n    return x\n", "gone", true),
        ("async def gone():\n    pass\n", "gone", true),
        ("# Comment.\ndef gone():\n    pass\n", "gone", true),
        // A decorator runs code when the module loads.
        ("@register\ndef gone():\n    pass\n", "gone", false),
        // So does a call in a default value or an annotation.
        ("def gone(x=make()):\n    pass\n", "gone", false),
        ("def gone() -> make():\n    pass\n", "gone", false),
        // A class body runs code (and `__init_subclass__` hooks).
        ("class Gone:\n    pass\n", "Gone", false),
        ("GONE = make()\n", "GONE", false),
    ];
    let kept = "def kept():\n    return 1\n";
    for (old, name, plain) in cases {
        let got = diff_entities("m.py", &format!("{kept}\n\n{old}"), kept);
        let want = if *plain {
            ChangedEntity::removed_plain_def("m.py", *name)
        } else {
            ChangedEntity::entity("m.py", *name)
        };
        assert_eq!(got, [want], "{old}");
    }
    // Changed, not deleted: no flag.
    let got = diff_entities(
        "m.py",
        "def f():\n    return 1\n",
        "def f():\n    return 2\n",
    );
    assert_eq!(got, [ChangedEntity::entity("m.py", "f")]);
    // Still defined under another kind: no flag.
    let got = diff_entities("m.py", "def f():\n    return 1\n", "f = 1\n");
    assert!(got.iter().all(|c| !c.removed_plain_def), "{got:?}");
}

/// The shape of packaging's `tags.py` case (bead yonk-2825): a hub module
/// (`utils.py`) imports one name from `tags.py`, and every test loads the
/// hub. Deleting a plain function from `tags.py` must select the tests that
/// can notice it, not every test that loads `tags.py`.
#[test]
fn deleted_plain_python_def_selects_the_code_that_names_it() {
    let repo = Scratch::new(
        "pyremoved",
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/tags.py",
                "class Tag:\n    pass\n\n\ndef ios():\n    return 1\n",
            ),
            ("pkg/utils.py", "from .tags import Tag\n\n\ndef parse():\n    return Tag()\n"),
            ("pkg/reexport.py", "from .tags import gone\n"),
            ("pkg/caller.py", "from . import tags\n\n\ndef call():\n    return tags.gone()\n"),
            ("pkg/dynamic.py", "from . import tags\n\n\ndef look(n):\n    return getattr(tags, n)\n"),
            ("tests/test_utils.py", "from pkg.utils import parse\n\n\ndef test_parse():\n    parse()\n"),
            ("tests/test_other.py", "import pkg.utils\n\n\ndef test_x():\n    pass\n"),
            ("tests/test_named.py", "from pkg.tags import gone\n\n\ndef test_gone():\n    gone()\n"),
            ("tests/test_caller.py", "from pkg.caller import call\n\n\ndef test_call():\n    call()\n"),
            ("tests/test_reexport.py", "import pkg.reexport\n\n\ndef test_x():\n    pass\n"),
            ("tests/test_dynamic.py", "from pkg.dynamic import look\n\n\ndef test_look():\n    look('x')\n"),
            (
                "tests/test_patched.py",
                "import pkg.utils\n\n\ndef test_patch(monkeypatch):\n    monkeypatch.setattr(\"pkg.tags.gone\", None)\n",
            ),
            (
                "pkg/mixed.py",
                "from . import tags\n\n\ndef run(k):\n    tags.ios()\n    return getattr(tags, k)()\n",
            ),
            (
                "tests/test_mixed.py",
                "from pkg.mixed import run\n\n\ndef test_run():\n    run('x')\n",
            ),
            ("pkg/star.py", "from .tags import *\n\nNAMES = [n for n in dir()]\n"),
            ("tests/test_star.py", "import pkg.star\n\n\ndef test_x():\n    pass\n"),
            (
                "tests/test_ios.py",
                "from pkg import tags\n\n\ndef test_ios():\n    tags.ios()\n",
            ),
            (
                "tests/test_ios_named.py",
                "from pkg.tags import ios\n\n\ndef test_ios():\n    ios()\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    let gone = selected(
        &map,
        &[ChangedEntity::removed_plain_def("pkg/tags.py", "gone")],
    );
    assert_eq!(
        gone,
        [
            "tests/test_caller.py",
            "tests/test_dynamic.py",
            "tests/test_mixed.py",
            "tests/test_named.py",
            "tests/test_patched.py",
            "tests/test_reexport.py",
            "tests/test_star.py",
        ]
    );
    // Without the flag (a decorated or unknown deletion) it is still a
    // whole-file change: every test that loads `tags.py`.
    let whole = selected(&map, &[ChangedEntity::entity("pkg/tags.py", "gone")]);
    assert_eq!(whole, selected(&map, &[ChangedEntity::file("pkg/tags.py")]));
    assert!(whole.contains(&"tests/test_utils.py".to_string()));
    assert!(whole.contains(&"tests/test_other.py".to_string()));
    // The flag only matters for a name the file no longer defines.
    let ios = selected(
        &map,
        &[ChangedEntity::removed_plain_def("pkg/tags.py", "ios")],
    );
    assert_eq!(
        ios,
        selected(&map, &[ChangedEntity::entity("pkg/tags.py", "ios")])
    );
}

/// Defs that a framework calls without naming them (pytest hooks,
/// xunit-style setup, module dunders, anything in a `conftest.py`) stay
/// whole-file changes when deleted.
#[test]
fn deleted_python_hooks_are_whole_file_changes() {
    let repo = Scratch::new(
        "pyremovedhooks",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/plugin.py", "def ios():\n    return 1\n"),
            (
                "tests/conftest.py",
                "pytest_plugins = [\"pkg.plugin\"]\nimport pkg.plugin\n",
            ),
            ("tests/test_a.py", "def test_x():\n    pass\n"),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    let cases: &[(&str, &str)] = &[
        ("tests/conftest.py", "helper"),
        ("tests/conftest.py", "pytest_collection_modifyitems"),
        ("pkg/plugin.py", "pytest_configure"),
        ("pkg/plugin.py", "__getattr__"),
        ("pkg/plugin.py", "setup_module"),
        ("pkg/plugin.py", "setUpModule"),
        ("pkg/plugin.py", "load_tests"),
    ];
    for (path, name) in cases {
        let got = selected(&map, &[ChangedEntity::removed_plain_def(*path, *name)]);
        assert_eq!(
            got,
            selected(&map, &[ChangedEntity::file(*path)]),
            "{path} {name}"
        );
        assert_eq!(got, ["tests/test_a.py"], "{path} {name}");
    }
    // A plain def of a `pytest_plugins` module is treated like one in a
    // `conftest.py` (see `deleted_def_of_a_pytest_plugin_is_a_whole_file_change`).
    assert_eq!(
        selected(
            &map,
            &[ChangedEntity::removed_plain_def("pkg/plugin.py", "gone")]
        ),
        ["tests/test_a.py"]
    );
}

/// pytest loads every module named in a `pytest_plugins` list (or single
/// string) like a `conftest.py`, so a plain def deleted from one may have
/// been called without anything naming it: a whole-file change. A module no
/// `pytest_plugins` names keeps the narrowing.
#[test]
fn deleted_def_of_a_pytest_plugin_is_a_whole_file_change() {
    let repo = Scratch::new(
        "pyplugins",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/plugin.py", "def ios():\n    return 1\n"),
            ("pkg/fixtures/__init__.py", "def tmp():\n    return 1\n"),
            ("pkg/single.py", "def ios():\n    return 1\n"),
            ("pkg/helpers.py", "def ios():\n    return 1\n"),
            (
                "conftest.py",
                "pytest_plugins = [\"pkg.plugin\", \"pkg.fixtures\"]\n",
            ),
            (
                "tests/test_a.py",
                "pytest_plugins = \"pkg.single\"\n\n\ndef test_x():\n    pass\n",
            ),
            ("tests/test_b.py", "def test_y():\n    pass\n"),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    for path in ["pkg/plugin.py", "pkg/fixtures/__init__.py", "pkg/single.py"] {
        // At least what a whole-file change selects.
        let got = selected(&map, &[ChangedEntity::removed_plain_def(path, "gone")]);
        for t in selected(&map, &[ChangedEntity::file(path)]) {
            assert!(got.contains(&t), "{path}: {t}");
        }
        assert!(!got.is_empty(), "{path}");
    }
    // The root conftest loads the listed plugins for every test.
    assert_eq!(
        selected(
            &map,
            &[ChangedEntity::removed_plain_def("pkg/plugin.py", "gone")]
        ),
        ["tests/test_a.py", "tests/test_b.py"]
    );
    // A plugin named only by one test module reaches that test.
    assert_eq!(
        selected(
            &map,
            &[ChangedEntity::removed_plain_def("pkg/single.py", "gone")]
        ),
        ["tests/test_a.py"]
    );
    // Not a plugin: nothing names `gone`, nothing is selected.
    assert!(selected(
        &map,
        &[ChangedEntity::removed_plain_def("pkg/helpers.py", "gone")]
    )
    .is_empty());
}

#[test]
fn deleted_plain_python_def_selects_attrgetter_users() {
    let repo = Scratch::new(
        "pyremovedattrgetter",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/tags.py", "def ios():\n    return 1\n"),
            (
                "pkg/dyn.py",
                "import operator\nfrom . import tags\n\n\ndef run(k):\n    tags.ios()\n    return operator.attrgetter(k)(tags)\n",
            ),
            ("tests/test_dyn.py", "from pkg.dyn import run\n\n\ndef test_run():\n    run('x')\n"),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    assert_eq!(
        selected(
            &map,
            &[ChangedEntity::removed_plain_def("pkg/tags.py", "gone")]
        ),
        ["tests/test_dyn.py"]
    );
}

#[test]
fn deleted_plain_python_def_with_an_unparseable_file_selects_that_file() {
    // A file that doesn't parse may mention the name anywhere.
    let repo = Scratch::new(
        "pyremovedbad",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/tags.py", "def ios():\n    return 1\n"),
            ("tests/test_bad.py", "def test_x(:\n    gone()\n"),
            (
                "tests/test_ok.py",
                "from pkg.tags import ios\n\n\ndef test_ios():\n    ios()\n",
            ),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    assert_eq!(
        selected(
            &map,
            &[ChangedEntity::removed_plain_def("pkg/tags.py", "gone")]
        ),
        ["tests/test_bad.py"]
    );
}

#[test]
fn python_word_and_string_helpers() {
    assert!(python::has_word("x = gone()", "gone"));
    assert!(python::has_word("\"pkg.tags.gone\"", "gone"));
    assert!(!python::has_word("x = gone_too()", "gone"));
    assert!(!python::has_word("x = not_gone", "gone"));
    assert!(!python::has_word("", "gone"));
    assert!(!python::has_word("gone", ""));
    let src = "X = \"gone\"\n\n\ndef f():\n    return getattr(m, \"gone\")\n\n\ndef g():\n    return \"gone_too\"\n";
    let owners = python::string_owners(src, "gone").unwrap();
    assert_eq!(owners.into_iter().collect::<Vec<_>>(), ["X", "f"]);
    assert!(python::string_owners("def f(:\n", "gone").is_none());
}

#[test]
fn deleted_plain_python_def_in_a_self_introspecting_module_is_the_whole_file() {
    // `globals()` at import time lists every def: deleting one changes
    // `REGISTRY`, so everything that loads the module is affected.
    for introspect in [
        "REGISTRY = dict(globals())\n",
        "import sys\n\n\ndef names():\n    return dir(sys.modules[__name__])\n",
    ] {
        let tags = format!("def ios():\n    return 1\n\n\n{introspect}");
        let repo = Scratch::new(
            "pyremovedself",
            &[
                ("pkg/__init__.py", ""),
                ("pkg/tags.py", &tags),
                (
                    "pkg/utils.py",
                    "from .tags import ios\n\n\ndef parse():\n    return 1\n",
                ),
                (
                    "tests/test_utils.py",
                    "from pkg.utils import parse\n\n\ndef test_parse():\n    parse()\n",
                ),
            ],
        );
        let map = TestMap::build(&repo.0, None).unwrap();
        assert_eq!(
            selected(
                &map,
                &[ChangedEntity::removed_plain_def("pkg/tags.py", "gone")]
            ),
            ["tests/test_utils.py"],
            "{introspect}"
        );
    }
}

/// pytest imports every module a `pytest_plugins` variable names when it
/// loads the file that lists it, whether or not anything imports the
/// module: a whole-file change to such a plugin selects the tests that
/// load the listing file (every test under a `conftest.py`, or the test
/// module itself), and a fixture defined there is visible to them by name.
#[test]
fn pytest_plugins_entries_are_linked_into_the_graph() {
    let repo = Scratch::new(
        "pypluginlinks",
        &[
            ("plugs/__init__.py", ""),
            (
                "plugs/root.py",
                "import pytest\n\n\n@pytest.fixture\ndef db():\n    return 1\n\n\n@pytest.fixture\ndef other():\n    return 2\n",
            ),
            ("plugs/nested.py", "pytest_plugins = (\"plugs.deep\",)\n"),
            (
                "plugs/deep.py",
                "import pytest\n\n\n@pytest.fixture\ndef deep_fix():\n    return 3\n",
            ),
            ("plugs/sub.py", "X = 1\n"),
            ("plugs/single.py", "Y = 1\n"),
            ("plugs/unlisted.py", "Z = 1\n"),
            (
                "conftest.py",
                "pytest_plugins = [\"plugs.root\", \"plugs.nested\"]\n",
            ),
            (
                "tests/sub/conftest.py",
                "pytest_plugins: list = []\npytest_plugins += [\"plugs.sub\"]\n",
            ),
            ("tests/test_db.py", "def test_db(db):\n    assert db\n"),
            ("tests/test_deep.py", "def test_deep(deep_fix):\n    pass\n"),
            (
                "tests/test_single.py",
                "pytest_plugins = \"plugs.single\"\n\n\ndef test_s():\n    pass\n",
            ),
            ("tests/sub/test_sub.py", "def test_sub():\n    pass\n"),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    let all = [
        "tests/sub/test_sub.py",
        "tests/test_db.py",
        "tests/test_deep.py",
        "tests/test_single.py",
    ];
    let file = |p: &str| selected(&map, &[ChangedEntity::file(p)]);
    let entity = |p: &str, e: &str| selected(&map, &[ChangedEntity::entity(p, e)]);
    // Listed by the root conftest, imported by nothing: every test.
    assert_eq!(file("plugs/root.py"), all);
    // A plugin listed by a plugin (in a tuple) is loaded too.
    assert_eq!(file("plugs/nested.py"), all);
    assert_eq!(file("plugs/deep.py"), all);
    // Importing `plugs.root` runs the package first.
    assert_eq!(file("plugs/__init__.py"), all);
    // Listed by a nested conftest (`+=`): only the tests under it.
    assert_eq!(file("plugs/sub.py"), ["tests/sub/test_sub.py"]);
    // Listed by a test module as one string: that test.
    assert_eq!(file("plugs/single.py"), ["tests/test_single.py"]);
    // Listed by nobody: nothing.
    assert!(file("plugs/unlisted.py").is_empty());
    // A plugin's fixture reaches the tests that request it by name, and
    // only those; a fixture of a plugin's plugin too.
    assert_eq!(entity("plugs/root.py", "db"), ["tests/test_db.py"]);
    assert!(entity("plugs/root.py", "other").is_empty());
    assert_eq!(entity("plugs/deep.py", "deep_fix"), ["tests/test_deep.py"]);
}

/// `-p` plugins of pytest config files load like `pytest_plugins` entries.
#[test]
fn pytest_config_plugins_are_linked_into_the_graph() {
    let repo = Scratch::new(
        "pyconfigplugins",
        &[
            ("pytest.ini", "[pytest]\naddopts = -q -p plugs.root -p no:plugs.unlisted\n"),
            ("pyproject.toml", "[tool.pytest.ini_options]\naddopts = [\"-p\", \"plugs.py\"]\n"),
            ("sub/setup.cfg", "[tool:pytest]\naddopts =\n    -p plugs.sub\n"),
            ("plugs/__init__.py", ""),
            (
                "plugs/root.py",
                "import pytest\n\npytest_plugins = [\"plugs.deep\"]\n\n\n@pytest.fixture\ndef db():\n    return 1\n\n\n@pytest.fixture\ndef other():\n    return 2\n",
            ),
            ("plugs/deep.py", "D = 1\n"),
            ("plugs/py.py", "P = 1\n"),
            ("plugs/sub.py", "S = 1\n"),
            ("plugs/unlisted.py", "U = 1\n"),
            ("plugs/nobody.py", "N = 1\n"),
            ("tests/test_db.py", "def test_db(db):\n    assert db\n"),
            ("sub/test_s.py", "def test_s():\n    pass\n"),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    let all = ["sub/test_s.py", "tests/test_db.py"];
    let file = |p: &str| selected(&map, &[ChangedEntity::file(p)]);
    let entity = |p: &str, e: &str| selected(&map, &[ChangedEntity::entity(p, e)]);
    assert_eq!(file("plugs/root.py"), all);
    assert_eq!(file("plugs/py.py"), all);
    assert_eq!(file("plugs/deep.py"), all);
    assert_eq!(file("plugs/sub.py"), ["sub/test_s.py"]);
    assert!(file("plugs/unlisted.py").is_empty());
    assert!(file("plugs/nobody.py").is_empty());
    assert_eq!(entity("plugs/root.py", "db"), ["tests/test_db.py"]);
    assert!(entity("plugs/root.py", "other").is_empty());
}

/// A def deleted from a plugin only a config names is a whole-file change.
#[test]
fn deleted_def_of_a_config_plugin_is_a_whole_file_change() {
    check_deleted_plugin(
        "pyconfigdeleted",
        ("pytest.ini", "[pytest]\naddopts = -p pkg.plugin\n"),
    );
}

#[test]
fn deleted_def_of_an_entry_point_plugin_is_a_whole_file_change() {
    check_deleted_plugin(
        "pyentrydeleted",
        (
            "pyproject.toml",
            "[project.entry-points.pytest11]\np = 'pkg.plugin'",
        ),
    );
}

fn check_deleted_plugin(name: &str, config: (&str, &str)) {
    let repo = Scratch::new(
        name,
        &[
            config,
            ("pkg/__init__.py", ""),
            ("pkg/plugin.py", "def ios():\n    return 1\n"),
            ("pkg/helpers.py", "def ios():\n    return 1\n"),
            ("tests/test_a.py", "def test_x():\n    pass\n"),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    let path = "pkg/plugin.py";
    let got = selected(&map, &[ChangedEntity::removed_plain_def(path, "gone")]);
    for t in selected(&map, &[ChangedEntity::file(path)]) {
        assert!(got.contains(&t), "{path}: {t}");
    }
    assert!(!got.is_empty());
    // A module no config names keeps the narrowing.
    assert!(selected(
        &map,
        &[ChangedEntity::removed_plain_def("pkg/helpers.py", "gone")]
    )
    .is_empty());
}

/// The forms of `pytest_plugins` the Python scanner reads, and the ones it
/// leaves out (computed names, a local variable of the same name).
#[test]
fn python_scanner_reads_pytest_plugins_entries() {
    let cases: &[(&str, &[&str])] = &[
        ("pytest_plugins = [\"a.b\", 'c']\n", &["a.b", "c"]),
        ("pytest_plugins = (\"a\",)\n", &["a"]),
        ("pytest_plugins = \"a.b.c\"\n", &["a.b.c"]),
        ("pytest_plugins: list[str] = [\"a\"]\n", &["a"]),
        ("pytest_plugins = []\npytest_plugins += [\"a\"]\n", &["a"]),
        (
            "pytest_plugins = []\npytest_plugins.append(\"a\")\npytest_plugins.extend([\"b\"])\n",
            &["a", "b"],
        ),
        ("if True:\n    pytest_plugins = [\"a\"]\n", &["a"]),
        (
            "pytest_plugins = [f\"a{x}\", \"not a module\", \"\"]\n",
            &[],
        ),
        ("def f():\n    pytest_plugins = [\"a\"]\n", &[]),
        ("other = [\"a\"]\n", &[]),
    ];
    for (src, want) in cases {
        let scan = scan::scan_file(Language::Python, src).expect("parses");
        assert_eq!(scan.plugins, *want, "{src:?}");
    }
}

#[test]
fn vitest_projects_follow_configs_with_non_standard_names() {
    const ROOT: &str = r#"export default defineConfig({ test: { projects: ["./pkg/vitest.unit.config.ts", "vitest.e2e.config.mts"] } });"#;
    const UNIT: &str = r#"export default defineProject({ test: { include: ["src/**/*.test-unit.ts"], exclude: ["src/old/**"] } });"#;
    const E2E: &str = r#"export default { test: { include: ["e2e/*.test-e2e.ts"] } };"#;
    const NESTED: &str =
        r#"export default { test: { projects: ["inner/vitest.deep.config.ts"] } };"#;
    const DEEP: &str = r#"export default { test: { include: ["*.test-deep.ts"] } };"#;
    const LOOP: &str =
        r#"export default { test: { projects: ["vitest.loop.config.ts"] } }; // test-loop"#;
    const COMPUTED: &str =
        r#"export default mergeConfig(base, { test: { include: ["x/*.test-unit.ts"] } });"#;
    const GLOB_REF: &str =
        r#"export default { test: { projects: ["pkg/vitest.*.config.ts"] } }; // test-unit"#;
    // Paths that can't be followed: the list is unknown, as before.
    const BAD_GLOB_REF: &str =
        r#"export default { test: { projects: ["pkg/vitest.!(a).config.ts"] } }; // test-unit"#;
    const UP_REF: &str =
        r#"export default { test: { projects: ["../vitest.unit.config.ts"] } }; // test-unit"#;
    const WORKSPACE: &str = r#"export default ["pkg/vitest.unit.config.ts"];"#;

    const INDEXED: &[&str] = &[
        "pkg/vitest.unit.config.ts",
        "vitest.e2e.config.mts",
        "nest/vitest.nested.config.ts",
        "nest/inner/vitest.deep.config.ts",
        "vitest.loop.config.ts",
        "comp/vitest.c.config.ts",
    ];
    // Files by path relative to the listing config's directory.
    let files = |path: &str| -> Option<String> {
        let text = match path {
            "pkg/vitest.unit.config.ts" => UNIT,
            "vitest.e2e.config.mts" => E2E,
            "nest/vitest.nested.config.ts" => NESTED,
            "nest/inner/vitest.deep.config.ts" => DEEP,
            "vitest.loop.config.ts" => LOOP,
            "comp/vitest.c.config.ts" => COMPUTED,
            _ => return None,
        };
        Some(text.to_string())
    };
    let list_refs = |prefix: &str| -> Vec<String> {
        INDEXED
            .iter()
            .filter(|p| p.starts_with(prefix))
            .map(|p| (*p).to_string())
            .collect()
    };
    const NESTING: &str =
        r#"export default { test: { projects: ["nest/vitest.nested.config.ts"] } };"#;
    const LOOPING: &str = r#"export default { test: { projects: ["vitest.loop.config.ts"] } };"#;
    const COMPUTING: &str =
        r#"export default { test: { projects: ["comp/vitest.c.config.ts"] } };"#;
    const MISSING: &str =
        r#"export default { test: { projects: ["gone/vitest.unit.config.ts"] } };"#;
    const MISSING_NAMED: &str =
        r#"export default { test: { projects: ["gone/vitest.unit.config.ts"] } }; // test-unit"#;

    // (config file, text, file relative to the config's dir, marker, selected)
    let cases: &[(&str, &str, &str, &str, bool)] = &[
        // The referenced config's globs, relative to its own directory.
        (
            "vitest.config.ts",
            ROOT,
            "pkg/src/a.test-unit.ts",
            "unit",
            true,
        ),
        (
            "vitest.config.ts",
            ROOT,
            "pkg/src/old/a.test-unit.ts",
            "unit",
            false,
        ),
        (
            "vitest.config.ts",
            ROOT,
            "pkg/lib/a.test-unit.ts",
            "unit",
            false,
        ),
        (
            "vitest.config.ts",
            ROOT,
            "src/a.test-unit.ts",
            "unit",
            false,
        ),
        ("vitest.config.ts", ROOT, "e2e/a.test-e2e.ts", "e2e", true),
        (
            "vitest.config.ts",
            ROOT,
            "pkg/e2e/a.test-e2e.ts",
            "e2e",
            false,
        ),
        (
            "vitest.workspace.ts",
            WORKSPACE,
            "pkg/src/a.test-unit.ts",
            "unit",
            true,
        ),
        (
            "vitest.workspace.ts",
            WORKSPACE,
            "pkg/a.test-unit.ts",
            "unit",
            false,
        ),
        // Project configs listing project configs.
        (
            "vitest.config.ts",
            NESTING,
            "nest/inner/a.test-deep.ts",
            "deep",
            true,
        ),
        (
            "vitest.config.ts",
            NESTING,
            "nest/a.test-deep.ts",
            "deep",
            false,
        ),
        // A cycle stops at the depth limit and falls back to the text match.
        ("vitest.config.ts", LOOPING, "a.test-loop.ts", "loop", true),
        (
            "vitest.config.ts",
            LOOPING,
            "a.test-other.ts",
            "other",
            false,
        ),
        // A referenced config we can't read statically: its text match,
        // even for files outside its directory (it may move its root).
        (
            "vitest.config.ts",
            COMPUTING,
            "anywhere/a.test-unit.ts",
            "unit",
            true,
        ),
        (
            "vitest.config.ts",
            COMPUTING,
            "anywhere/a.test-other.ts",
            "other",
            false,
        ),
        // A missing config: the text match over the listing config.
        (
            "vitest.config.ts",
            MISSING,
            "gone/src/a.test-unit.ts",
            "unit",
            false,
        ),
        (
            "vitest.config.ts",
            MISSING_NAMED,
            "gone/src/a.test-unit.ts",
            "unit",
            true,
        ),
        // Supported globs expand against the indexed files.
        (
            "vitest.config.ts",
            GLOB_REF,
            "pkg/src/a.test-unit.ts",
            "unit",
            true,
        ),
        (
            "vitest.config.ts",
            GLOB_REF,
            "pkg/src/old/a.test-unit.ts",
            "unit",
            false,
        ),
        (
            "vitest.config.ts",
            GLOB_REF,
            "anywhere/a.test-unit.ts",
            "unit",
            false,
        ),
        // Unsupported globs and `..` paths aren't followed: the whole config is unknown.
        (
            "vitest.config.ts",
            BAD_GLOB_REF,
            "anywhere/a.test-unit.ts",
            "unit",
            true,
        ),
        (
            "vitest.config.ts",
            UP_REF,
            "anywhere/a.test-unit.ts",
            "unit",
            true,
        ),
    ];
    for (name, text, rel, suffix, want) in cases {
        assert_eq!(
            super::ecma::config_selects(name, text, rel, suffix, &files, &list_refs),
            *want,
            "{name} selects {rel}"
        );
    }
}

#[test]
fn vitest_project_configs_with_non_standard_names_select_their_tests() {
    let all = map("ts_project_refs").tests();
    let tests: Vec<&str> = all.iter().map(|t| t.path.as_str()).collect();
    // `math.test-fixtures.ts` matches neither project's globs: a helper.
    assert_eq!(
        tests,
        [
            "packages/app/src/math.test-d.ts",
            "packages/app/src/math.test-unit.ts",
        ]
    );
    run_cases(
        "ts_project_refs",
        &[(
            "packages/app/src/math.ts",
            Some("add"),
            &["packages/app/src/math.test-unit.ts"],
        )],
    );
}

#[test]
fn vitest_referenced_project_globs_discover_plain_files() {
    let repo = Scratch::new(
        "vitest-plain-ref",
        &[
            (
                "package.json",
                r#"{ "devDependencies": { "vitest": "4" } }"#,
            ),
            (
                "vitest.config.ts",
                r#"export default defineConfig({ test: { projects: ["./pkg/vitest.unit.config.ts"] } });"#,
            ),
            (
                "pkg/vitest.unit.config.ts",
                r#"export default defineProject({ test: { include: ["test/**/*.ts"], exclude: ["test/fixtures/**"] } });"#,
            ),
            (
                "pkg/src/add.ts",
                "export function add(a: number, b: number) { return a + b; }\n",
            ),
            (
                "pkg/src/unused.ts",
                "export function unused() { return 0; }\n",
            ),
            (
                "pkg/test/add.ts",
                "import { add } from '../src/add';\ntest('add', () => add(1, 2));\n",
            ),
            (
                "pkg/test/fixtures/pairs.ts",
                "export const pairs = [[1, 2]];\n",
            ),
            ("test/add.ts", "test('root lookalike', () => {});\n"),
            // An unreferenced config must not make the sibling a project.
            (
                "pkg2/vitest.other.config.ts",
                r#"export default { test: { include: ["test/**/*.ts"] } };"#,
            ),
            ("pkg2/test/add.ts", "test('sibling lookalike', () => {});\n"),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    let all = map.tests();
    let tests: Vec<(&str, Framework)> =
        all.iter().map(|t| (t.path.as_str(), t.framework)).collect();
    // Excluded fixtures, unmatched sources, and root/sibling lookalikes stay
    // source files. Only the referenced project's own directory is rebased.
    assert_eq!(tests, [("pkg/test/add.ts", Framework::Vitest)]);
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("pkg/src/add.ts", "add")]),
        ["pkg/test/add.ts"]
    );
}

#[test]
fn vitest_plain_discovery_follows_refs_only_workspaces_and_nested_refs() {
    let repo = Scratch::new(
        "vitest-plain-nested-refs",
        &[
            (
                "package.json",
                r#"{ "devDependencies": { "vitest": "4" } }"#,
            ),
            // No inline projects: the refs themselves must keep this config
            // eligible for plain-file discovery.
            (
                "vitest.workspace.ts",
                r#"export default defineWorkspace(["./vitest.unit.config.ts"]);"#,
            ),
            // A same-directory ref, followed by a nested `.mts` config.
            (
                "vitest.unit.config.ts",
                r#"export default defineProject({ test: { include: ["checks/**/*.ts"], projects: ["nested/vitest.types.config.mts"] } });"#,
            ),
            (
                "nested/vitest.types.config.mts",
                r#"export default defineProject({ test: { include: [], typecheck: { include: ["types/**/*.ts"], exclude: ["types/skip/**"] } } });"#,
            ),
            ("checks/plain.ts", "test('plain', () => {});\n"),
            ("nested/types/plain.ts", "test('types', () => {});\n"),
            ("nested/types/skip/no.ts", "test('excluded', () => {});\n"),
            ("nested/other/no.ts", "export const no = 0;\n"),
        ],
    );
    let tests = TestMap::build(&repo.0, None).unwrap().tests();
    assert_eq!(
        tests.iter().map(|t| t.path.as_str()).collect::<Vec<_>>(),
        ["checks/plain.ts", "nested/types/plain.ts"]
    );
}

#[test]
fn vitest_plain_refs_ignore_missing_and_computed_configs() {
    let repo = Scratch::new(
        "vitest-plain-invalid-refs",
        &[
            (
                "vitest.config.ts",
                r#"export default { test: { projects: [
  "./missing/vitest.unit.config.ts",
  "./computed/vitest.unit.config.ts",
  "./valid/vitest.unit.config.ts"
] } }; // include: ["missing/test/**/*.ts", "computed/test/**/*.ts"]"#,
            ),
            (
                "computed/vitest.unit.config.ts",
                r#"export default mergeConfig(base, { test: { include: ["test/**/*.ts"] } });"#,
            ),
            (
                "valid/vitest.unit.config.ts",
                r#"export default { test: { include: ["test/**/*.ts"] } };"#,
            ),
            ("missing/test/no.ts", "test('missing', () => {});\n"),
            ("computed/test/no.ts", "test('computed', () => {});\n"),
            ("valid/test/yes.ts", "test('valid', () => {});\n"),
        ],
    );
    let tests = TestMap::build(&repo.0, None).unwrap().tests();
    // Neither config text nor a missing/computed ref is a plain-glob fallback;
    // a valid sibling ref is still followed.
    assert_eq!(
        tests.iter().map(|t| t.path.as_str()).collect::<Vec<_>>(),
        ["valid/test/yes.ts"]
    );
}

#[test]
fn vitest_plain_discovery_does_not_speculate_about_unsupported_refs() {
    let repo = Scratch::new(
        "vitest-plain-unsupported-ref",
        &[
            (
                "vitest.config.ts",
                r#"export default { test: { projects: ["pkg/vitest.!(a).config.ts"] } }; // include: ["pkg/test/**/*.ts"]"#,
            ),
            (
                "pkg/vitest.unit.config.ts",
                r#"export default { test: { include: ["test/**/*.ts"] } };"#,
            ),
            ("pkg/test/no.ts", "test('not selected', () => {});\n"),
            ("pkg2/test/no.ts", "test('also not selected', () => {});\n"),
        ],
    );
    let tests = TestMap::build(&repo.0, None).unwrap().tests();
    assert!(tests.is_empty(), "{tests:?}");
}

#[test]
fn vitest_plain_refs_terminate_on_cycles_and_honor_the_depth_boundary() {
    let repo = Scratch::new(
        "vitest-plain-ref-depth",
        &[
            (
                "vitest.config.ts",
                r#"export default { test: { projects: [
  "cycle/vitest.a.config.ts",
  "depth/vitest.one.config.ts",
  "valid/vitest.unit.config.ts"
] } };"#,
            ),
            (
                "cycle/vitest.a.config.ts",
                r#"export default { test: { projects: ["vitest.b.config.ts"] } }; // include: ["test/**/*.ts"]"#,
            ),
            (
                "cycle/vitest.b.config.ts",
                r#"export default { test: { projects: ["vitest.a.config.ts"] } };"#,
            ),
            (
                "depth/vitest.one.config.ts",
                r#"export default { test: { projects: ["vitest.two.config.ts"] } };"#,
            ),
            (
                "depth/vitest.two.config.ts",
                r#"export default { test: { projects: ["vitest.three.config.ts"] } };"#,
            ),
            (
                "depth/vitest.three.config.ts",
                r#"export default { test: { projects: ["vitest.four.config.ts"] } };"#,
            ),
            // Four ref edges from the root: this config's own projects count,
            // but its ref to a fifth config is not followed.
            (
                "depth/vitest.four.config.ts",
                r#"export default { test: { include: ["test/**/*.ts"], projects: ["vitest.five.config.ts"] } };"#,
            ),
            (
                "depth/vitest.five.config.ts",
                r#"export default { test: { include: ["too-deep/**/*.ts"] } };"#,
            ),
            (
                "valid/vitest.unit.config.ts",
                r#"export default { test: { include: ["test/**/*.ts"] } };"#,
            ),
            ("cycle/test/no.ts", "test('cycle', () => {});\n"),
            ("depth/test/at-limit.ts", "test('at limit', () => {});\n"),
            ("depth/too-deep/no.ts", "test('too deep', () => {});\n"),
            ("valid/test/yes.ts", "test('valid', () => {});\n"),
        ],
    );
    let tests = TestMap::build(&repo.0, None).unwrap().tests();
    assert_eq!(
        tests.iter().map(|t| t.path.as_str()).collect::<Vec<_>>(),
        ["depth/test/at-limit.ts", "valid/test/yes.ts"]
    );
}

#[test]
fn vitest_glob_projects_expand_against_indexed_files() {
    let repo = Scratch::new(
        "vitest-glob-projects",
        &[
            (
                "package.json",
                r#"{ "devDependencies": { "vitest": "4" } }"#,
            ),
            (
                "vitest.config.ts",
                r#"export default defineConfig({
  test: {
    projects: [
      "./packages/*/vitest.unit.config.ts",
      "packages/*/vitest.*.config.{mts,js}",
      "packages/*",
      "!packages/skip/vitest.unit.config.ts"
    ]
  }
});"#,
            ),
            (
                "packages/a/vitest.unit.config.ts",
                r#"export default defineProject({
  test: {
    include: ["test/**/*.ts"],
    exclude: ["test/skip/**"],
    typecheck: { enabled: true, include: ["src/**/*.test-d.ts"] }
  }
});"#,
            ),
            (
                "packages/a/src/add.ts",
                "export function add(a: number, b: number) { return a + b; }\n",
            ),
            (
                "packages/a/test/add.ts",
                "import { add } from '../src/add';\ntest('add', () => add(1, 2));\n",
            ),
            ("packages/a/test/skip/no.ts", "test('skip', () => {});\n"),
            ("packages/a/src/add.test-d.ts", "expectType<number>(1);\n"),
            (
                "packages/b/vitest.e2e.config.mts",
                r#"export default { test: { include: ["e2e/*.test-e2e.ts", "e2e/*.ts"] } };"#,
            ),
            (
                "packages/b/vitest.config.ts",
                r#"export default { test: { include: ["std/**/*.ts"] } };"#,
            ),
            ("packages/b/e2e/smoke.ts", "test('smoke', () => {});\n"),
            ("packages/b/e2e/app.test-e2e.ts", "test('e2e', () => {});\n"),
            ("packages/b/std/base.ts", "test('std', () => {});\n"),
            // Does not match `./packages/*/vitest.unit.config.ts` or `*.{mts,js}`.
            (
                "packages/c/vitest.other.config.ts",
                r#"export default { test: { include: ["test/**/*.ts"], typecheck: { include: ["src/**/*.test-d.ts"] } } };"#,
            ),
            ("packages/c/test/no.ts", "test('no', () => {});\n"),
            ("packages/c/src/no.test-d.ts", "expectType<number>(1);\n"),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    let all = map.tests();
    let tests: Vec<(&str, Framework)> =
        all.iter().map(|t| (t.path.as_str(), t.framework)).collect();
    assert_eq!(
        tests,
        [
            ("packages/a/src/add.test-d.ts", Framework::Vitest),
            ("packages/a/test/add.ts", Framework::Vitest),
            ("packages/b/e2e/app.test-e2e.ts", Framework::Vitest),
            ("packages/b/e2e/smoke.ts", Framework::Vitest),
            ("packages/b/std/base.ts", Framework::Vitest),
        ]
    );
    assert_eq!(
        selected(
            &map,
            &[ChangedEntity::entity("packages/a/src/add.ts", "add")]
        ),
        ["packages/a/test/add.ts"]
    );
}

#[test]
fn vitest_glob_projects_follow_nested_globs_workspaces_and_subroots() {
    let repo = Scratch::new(
        "vitest-glob-nested-subroot",
        &[
            (
                "apps/monorepo/package.json",
                r#"{ "devDependencies": { "vitest": "4" } }"#,
            ),
            (
                "apps/monorepo/vitest.workspace.ts",
                r#"export default defineWorkspace(["packages/**/vitest.*.ts", "apps/*/vitest.none.config.ts"]); // test-feat"#,
            ),
            (
                "apps/monorepo/packages/web/vitest.unit.config.ts",
                r#"export default defineProject({ test: { projects: ["features/*/vitest.feat.config.ts"] } });"#,
            ),
            // A standard config in the same subtree must not be misread as a
            // non-standard ref even when `**` / `*` would match its path.
            (
                "apps/monorepo/packages/web/vitest.workspace.ts",
                r#"export default ["features/extra/*.extra.config.ts"];"#,
            ),
            (
                "apps/monorepo/packages/web/features/extra/vitest.extra.config.ts",
                r#"export default { test: { include: ["extra/**/*.ts"] } };"#,
            ),
            (
                "apps/monorepo/packages/web/features/auth/vitest.feat.config.ts",
                r#"export default { test: { include: ["checks/**/*.ts", "checks/**/*.test-feat.ts"] } };"#,
            ),
            (
                "apps/monorepo/packages/web/features/auth/checks/login.ts",
                "test('login', () => {});\n",
            ),
            (
                "apps/monorepo/packages/web/features/auth/checks/login.test-feat.ts",
                "test('login feat', () => {});\n",
            ),
            (
                "apps/monorepo/packages/web/features/extra/extra/one.ts",
                "test('extra', () => {});\n",
            ),
            (
                "apps/monorepo/packages/other/other.test-feat.ts",
                "export const helper = 1;\n",
            ),
        ],
    );
    let tests = TestMap::build(&repo.0, None).unwrap().tests();
    assert_eq!(
        tests.iter().map(|t| t.path.as_str()).collect::<Vec<_>>(),
        [
            "apps/monorepo/packages/web/features/auth/checks/login.test-feat.ts",
            "apps/monorepo/packages/web/features/auth/checks/login.ts",
            "apps/monorepo/packages/web/features/extra/extra/one.ts",
        ]
    );
}

#[test]
fn vitest_glob_projects_zero_matches_and_standard_globs() {
    let repo = Scratch::new(
        "vitest-glob-zero-matches",
        &[
            (
                "vitest.config.ts",
                r#"export default { test: { projects: ["packages/*/vitest.unit.config.ts", "packages/*/vitest.config.*"] } }; // include: ["packages/a/test/**/*.ts"]"#,
            ),
            (
                "packages/a/vitest.config.ts",
                r#"export default { test: { include: ["std/**/*.ts"] } };"#,
            ),
            ("packages/a/test/no.ts", "test('no', () => {});\n"),
            ("packages/a/std/yes.ts", "test('yes', () => {});\n"),
        ],
    );
    let tests = TestMap::build(&repo.0, None).unwrap().tests();
    assert_eq!(
        tests.iter().map(|t| t.path.as_str()).collect::<Vec<_>>(),
        ["packages/a/std/yes.ts"]
    );
}

#[test]
fn deleted_ecma_function_flags() {
    for path in ["m.ts", "m.tsx", "m.js"] {
        for old in [
            "function gone(){}",
            "export function gone(){}",
            "async function gone(){}",
            "function* gone(){}",
            "// doc\nexport function gone(x=make()){}",
        ] {
            assert_eq!(
                diff_entities(path, old, ""),
                [ChangedEntity::removed_plain_def(path, "gone")],
                "{path} {old}"
            );
        }
        for old in [
            "export default function gone(){}",
            "const gone = () => 1",
            "class Gone {}",
        ] {
            assert!(
                diff_entities(path, old, "")
                    .iter()
                    .all(|c| !c.removed_plain_def),
                "{old}"
            );
        }
        for new in ["function gone(){return 1}", "const gone = 1"] {
            assert!(diff_entities(path, "function gone(){}", new)
                .iter()
                .all(|c| !c.removed_plain_def));
        }
    }
    for old in [
        "declare function gone():void;",
        "function gone(x:number):void;\nfunction gone(x:any){}",
    ] {
        assert!(diff_entities("m.ts", old, "")
            .iter()
            .all(|c| !c.removed_plain_def));
    }
}

#[test]
fn deleted_ecma_helper_does_not_select_hub() {
    let path = "src/duration.js";
    let repo=Scratch::new("duration",&[
(path,"export class Duration { toISO(){return 'iso'} }"),
("src/datetime.js","import { Duration } from './duration'; export function now(){return new Duration()}"),
("iso.test.js","import {now} from './src/datetime'; now().toISO()"),
("other.test.js","import {now} from './src/datetime'; now()"),
]);
    let map = TestMap::build(&repo.0, None).unwrap();
    let method = ChangedEntity::entity(path, "Duration.toISO");
    let got = selected(
        &map,
        &[
            method.clone(),
            ChangedEntity::removed_plain_def(path, "toISONumber"),
        ],
    );
    assert_eq!(got, selected(&map, &[method]));
    assert_eq!(got, ["iso.test.js"]);
    assert_eq!(selected(&map, &[ChangedEntity::file(path)]).len(), 2);
}

#[test]
fn deleted_ecma_function_observers() {
    let repo = Scratch::new(
        "observers",
        &[
            ("duration.js", "export class Duration {}"),
            ("index.ts", "export * from './duration'"),
            ("outer.ts", "export * from './index'"),
            ("direct.ts", "import {toISONumber as f} from './duration'"),
            ("direct.test.js", "import './direct'"),
            ("spy.test.tsx", "jest.spyOn(d, 'toISONumber')"),
            (
                "namespace.test.js",
                "import * as d from './duration'; Object.keys(d)",
            ),
            ("barrel.test.ts", "import {toISONumber} from './index'"),
            (
                "outer.test.ts",
                "import * as d from './outer'; Object.keys(d)",
            ),
            ("eval.test.js", "eval('toISONumber(1, 2)')"),
            ("string.test.js", "run('toISONumber(1, 2)')"),
            ("global.test.js", "globalThis.toISONumber()"),
            ("load.test.js", "import './duration'"),
            ("unknown.test.js", "function ("),
        ],
    );
    let map = TestMap::build(&repo.0, None).unwrap();
    assert_eq!(
        selected(
            &map,
            &[ChangedEntity::removed_plain_def(
                "duration.js",
                "toISONumber"
            )]
        ),
        [
            "barrel.test.ts",
            "direct.test.js",
            "eval.test.js",
            "global.test.js",
            "namespace.test.js",
            "outer.test.ts",
            "spy.test.tsx",
            "string.test.js",
            "unknown.test.js"
        ]
    );
}

#[test]
fn pytest_entry_points_are_linked_into_the_graph() {
    let repo = Scratch::new("entrypoints", &[
        ("pyproject.toml", "[project.entry-points.pytest11]\nroot = 'plugs.root'\n[project.entry-points.console_scripts]\ncli = 'plugs.cli:main'"),
        ("sub/setup.cfg", "[options.entry_points]\npytest11 =\n    x = subplug.x"),
        ("setup.py", "setup(entry_points={'pytest11': ['sp = plugs.sp']})"),
        ("plugs/root.py", "import pytest\n@pytest.fixture\ndef db():\n    return 1\n"),
        ("src/subplug/x.py", "X = 1\n"),
        ("plugs/sp.py", "P = 1\n"),
        ("plugs/cli.py", "C = 1\n"),
        ("plugs/unlisted.py", "U = 1\n"),
        ("tests/test_db.py", "def test_db(db):\n    assert db\n"),
        ("sub/test_s.py", "def test_s():\n    pass\n"),
    ]);
    let map = TestMap::build(&repo.0, None).unwrap();
    for path in ["plugs/root.py", "src/subplug/x.py", "plugs/sp.py"] {
        assert_eq!(
            selected(&map, &[ChangedEntity::file(path)]),
            ["sub/test_s.py", "tests/test_db.py"],
            "{path}"
        );
    }
    assert_eq!(
        selected(&map, &[ChangedEntity::entity("plugs/root.py", "db")]),
        ["tests/test_db.py"]
    );
    for path in ["plugs/cli.py", "plugs/unlisted.py"] {
        assert!(selected(&map, &[ChangedEntity::file(path)]).is_empty());
    }
}
