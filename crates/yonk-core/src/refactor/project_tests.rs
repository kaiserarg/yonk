//! Manifest resolvers: one unit table per resolver, and each one end to end
//! through `plan`.

use super::*;
use crate::refactor::{plan, Op, RefactorError, SourceFile};

fn project(files: &[(&str, &str)]) -> Project {
    let srcs: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    Project::from_files(&srcs)
}

fn rename(file: &str, symbol: &str, to: &str) -> Op {
    Op::Rename {
        file: file.into(),
        symbol: symbol.into(),
        to: to.into(),
        via: Vec::new(),
    }
}

/// Run `op` over `files`; the rewritten files as (path, text).
fn run(files: &[(&str, &str)], op: &Op) -> Result<Vec<(String, String)>, RefactorError> {
    let srcs: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    Ok(plan(&srcs, op)?
        .changes
        .into_iter()
        .map(|c| (c.path, c.new_text))
        .collect())
}

fn changed<'a>(out: &'a [(String, String)], path: &str) -> Option<&'a str> {
    out.iter().find(|(p, _)| p == path).map(|(_, t)| t.as_str())
}

// ---- tsconfig paths / baseUrl ------------------------------------------

const TSCONFIG: &str = r#"{
  // comments and trailing commas, as tsc accepts
  "compilerOptions": {
    "baseUrl": ".",
    /* aliases */
    "paths": {
      "@/*": ["src/*"],
      "@lib": ["src/lib/index.ts"],
      "@x/*": ["missing/*", "src/*",],
    },
  },
}"#;

#[test]
fn tsconfig_resolver() {
    let p = project(&[
        ("tsconfig.json", TSCONFIG),
        (
            "web/jsconfig.json",
            r#"{"compilerOptions": {"paths": {"~/*": ["./app/*"]}}}"#,
        ),
        ("src/lib.ts", ""),
        ("src/lib/index.ts", ""),
        ("src/util/fmt.ts", ""),
        ("web/app/a.js", ""),
    ]);
    // (importer, specifier, resolved file)
    let cases: &[(&str, &str, Option<&str>)] = &[
        ("src/main.ts", "@/lib", Some("src/lib")),
        ("deep/x/y.ts", "@/util/fmt.js", Some("src/util/fmt.js")),
        ("src/main.ts", "@lib", Some("src/lib/index.ts")),
        // the first substitution does not exist; the second does
        ("src/main.ts", "@x/lib", Some("src/lib")),
        // baseUrl
        ("src/main.ts", "src/util/fmt", Some("src/util/fmt")),
        // a package, and an alias to a file that does not exist
        ("src/main.ts", "react", None),
        ("src/main.ts", "@/nope", None),
        // the nearest config wins: web/ has no `@/` alias, and no baseUrl
        ("web/b.js", "@/lib", None),
        ("web/b.js", "~/a", Some("web/app/a")),
    ];
    for (importer, spec, want) in cases {
        assert_eq!(
            p.ts_resolve(importer, spec).as_deref(),
            *want,
            "{importer} imports {spec}"
        );
    }
    // A config that does not parse is ignored.
    let broken = project(&[("tsconfig.json", "{ nope"), ("src/lib.ts", "")]);
    assert_eq!(broken.ts_resolve("a.ts", "src/lib"), None);
}

/// When two `paths` patterns with the same prefix match, tsc takes the first in
/// the file.
#[test]
fn tsconfig_paths_with_one_prefix_keep_file_order() {
    const SUFFIX_FIRST: &str =
        r#"{"compilerOptions": {"paths": {"@x/*-y": ["shared/*"], "@x/*": ["src/*"]}}}"#;
    const SUFFIX_LAST: &str =
        r#"{"compilerOptions": {"paths": {"@x/*": ["src/*"], "@x/*-y": ["shared/*"]}}}"#;
    const FIRST_MISSING: &str =
        r#"{"compilerOptions": {"paths": {"@x/*-y": ["missing/*"], "@x/*": ["src/*"]}}}"#;
    const EXACT_LAST: &str =
        r#"{"compilerOptions": {"paths": {"@x/*": ["src/*"], "@x/lib-y": ["shared/lib.ts"]}}}"#;
    const LONGER_LAST: &str =
        r#"{"compilerOptions": {"paths": {"@*": ["shared/*"], "@x/*": ["src/*"]}}}"#;
    type Case<'a> = (&'a [(&'a str, &'a str)], &'a str, Option<&'a str>);
    // (configs, specifier, resolved file)
    let cases: &[Case] = &[
        (
            &[("tsconfig.json", SUFFIX_FIRST)],
            "@x/lib-y",
            Some("shared/lib"),
        ),
        (
            &[("tsconfig.json", SUFFIX_LAST)],
            "@x/lib-y",
            Some("src/lib-y"),
        ),
        // only `@x/*` matches
        (
            &[("tsconfig.json", SUFFIX_FIRST)],
            "@x/lib",
            Some("src/lib"),
        ),
        // the first match wins even when its file does not exist
        (&[("tsconfig.json", FIRST_MISSING)], "@x/lib-y", None),
        // an exact pattern, and a longer prefix, win from any position
        (
            &[("tsconfig.json", EXACT_LAST)],
            "@x/lib-y",
            Some("shared/lib.ts"),
        ),
        (&[("tsconfig.json", LONGER_LAST)], "@x/lib", Some("src/lib")),
        // the order survives `extends`
        (
            &[
                ("tsconfig.json", r#"{"extends": "./base.json"}"#),
                ("base.json", SUFFIX_FIRST),
            ],
            "@x/lib-y",
            Some("shared/lib"),
        ),
    ];
    for (configs, spec, want) in cases {
        let mut files = vec![
            ("src/lib.ts", ""),
            ("src/lib-y.ts", ""),
            ("shared/lib.ts", ""),
        ];
        files.extend_from_slice(configs);
        assert_eq!(
            project(&files).ts_resolve("main.ts", spec).as_deref(),
            *want,
            "{spec} with {configs:?}"
        );
    }
}

#[test]
fn tsconfig_alias_imports_are_renamed() {
    let files = [
        ("tsconfig.json", TSCONFIG),
        (
            "src/lib.ts",
            "export function foo(a: number) {\n  return a;\n}\n",
        ),
        (
            "src/app/main.ts",
            "import { foo } from '@/lib';\nimport { foo as g } from 'other-pkg';\nfoo(1);\n",
        ),
        // no tsconfig alias matches here: an npm package
        ("src/app/pkg.ts", "import { foo } from 'lib';\nfoo(2);\n"),
    ];
    let out = run(&files, &rename("src/lib.ts", "foo", "bar")).unwrap();
    assert_eq!(
        changed(&out, "src/app/main.ts"),
        Some("import { bar } from '@/lib';\nimport { foo as g } from 'other-pkg';\nbar(1);\n")
    );
    assert_eq!(changed(&out, "src/app/pkg.ts"), None);
    // Without the tsconfig the alias is not followed (status quo).
    let out = run(&files[1..], &rename("src/lib.ts", "foo", "bar")).unwrap();
    assert_eq!(changed(&out, "src/app/main.ts"), None);
}

// ---- Cargo.toml crate names ----------------------------------------------

#[test]
fn cargo_resolver() {
    let cases: &[(&str, Option<&str>)] = &[
        (
            "[package]\nname = \"my-crate\"\nversion = \"0.1.0\"\n",
            Some("my_crate"),
        ),
        (
            "[package]\nname = 'pkg'\n\n[lib]\nname = \"renamed\" # comment\n",
            Some("renamed"),
        ),
        (
            "[dependencies]\nname = \"x\"\n[package]\nname=\"p\"\n",
            Some("p"),
        ),
        ("[workspace]\nmembers = [\"crates/*\"]\n", None),
        ("[package]\nname = \"bad name\"\n", None),
    ];
    for (text, want) in cases {
        assert_eq!(cargo_crate_name(text).as_deref(), *want, "{text}");
    }
    let p = project(&[
        ("Cargo.toml", "[package]\nname = \"rootpkg\"\n"),
        ("crates/a/Cargo.toml", "[workspace]\n"),
    ]);
    assert_eq!(p.crate_name(""), Some(Some("rootpkg")));
    assert_eq!(p.crate_name("crates/a"), Some(None));
    assert_eq!(p.crate_name("crates/b"), None);
}

#[test]
fn cargo_names_are_followed() {
    let lib = "pub mod m;\n";
    let m = "pub fn foo(x: u8) {}\n";
    // A package at the repository root: its name comes from Cargo.toml.
    let root = [
        ("Cargo.toml", "[package]\nname = \"root-pkg\"\n"),
        ("src/lib.rs", lib),
        ("src/m.rs", m),
        ("tests/t.rs", "use root_pkg::m::foo;\nfn t() { foo(1); }\n"),
    ];
    let out = run(&root, &rename("src/m.rs", "foo", "bar")).unwrap();
    assert_eq!(
        changed(&out, "tests/t.rs"),
        Some("use root_pkg::m::bar;\nfn t() { bar(1); }\n")
    );
    // Without it, the root crate's name is unknown and the refactor refuses.
    assert!(matches!(
        run(&root[1..], &rename("src/m.rs", "foo", "bar")),
        Err(RefactorError::CannotRewrite { .. })
    ));
    // A renamed library: `[lib] name` wins over the directory's name.
    let renamed = [
        (
            "crates/core/Cargo.toml",
            "[package]\nname = \"core-pkg\"\n[lib]\nname = \"fastcore\"\n",
        ),
        ("crates/core/src/lib.rs", lib),
        ("crates/core/src/m.rs", m),
        (
            "crates/core/tests/t.rs",
            "use fastcore::m::foo;\nfn t() { foo(1); core::m::foo(2); }\n",
        ),
    ];
    let out = run(&renamed, &rename("crates/core/src/m.rs", "foo", "bar")).unwrap();
    assert_eq!(
        changed(&out, "crates/core/tests/t.rs"),
        Some("use fastcore::m::bar;\nfn t() { bar(1); core::m::foo(2); }\n")
    );
}

// ---- go.mod module paths --------------------------------------------------

#[test]
fn go_mod_resolver() {
    let cases: &[(&str, Option<&str>)] = &[
        ("module example.com/m\n\ngo 1.22\n", Some("example.com/m")),
        (
            "// c\nmodule \"example.com/q\" // trailing\n",
            Some("example.com/q"),
        ),
        ("modulex foo\n", None),
        ("go 1.22\n", None),
    ];
    for (text, want) in cases {
        assert_eq!(go_module(text).as_deref(), *want, "{text}");
    }
    let p = project(&[
        ("go.mod", "module example.com/m\n"),
        ("tools/go.mod", "module example.com/tools\n"),
    ]);
    // (package directory, import path)
    let cases: &[(&str, Option<&str>)] = &[
        ("", Some("example.com/m")),
        ("internal/util", Some("example.com/m/internal/util")),
        ("tools/gen", Some("example.com/tools/gen")),
        ("toolsx", Some("example.com/m/toolsx")),
    ];
    for (dir, want) in cases {
        assert_eq!(p.go_import_path(dir).as_deref(), *want, "{dir}");
    }
    assert_eq!(project(&[]).go_import_path("util"), None);
}

#[test]
fn go_module_paths_are_exact() {
    let root_pkg = "package m\n\nfunc Fetch() {}\n";
    let util = "package util\n\nfunc Fetch() {}\n";
    let files = [
        ("go.mod", "module example.com/m\n"),
        ("m.go", root_pkg),
        ("util/util.go", util),
        // imports the root-level package by the module path
        (
            "cmd/a/main.go",
            "package main\n\nimport \"example.com/m\"\n\nfunc main() { m.Fetch() }\n",
        ),
        // another module's `util`: a path suffix match, not this package
        (
            "cmd/b/main.go",
            "package main\n\nimport \"github.com/other/util\"\n\nfunc main() { util.Fetch() }\n",
        ),
        (
            "cmd/c/main.go",
            "package main\n\nimport \"example.com/m/util\"\n\nfunc main() { util.Fetch() }\n",
        ),
    ];
    let out = run(&files, &rename("m.go", "Fetch", "Get")).unwrap();
    assert_eq!(
        changed(&out, "cmd/a/main.go"),
        Some("package main\n\nimport \"example.com/m\"\n\nfunc main() { m.Get() }\n")
    );
    assert_eq!(changed(&out, "cmd/c/main.go"), None);

    let out = run(&files, &rename("util/util.go", "Fetch", "Get")).unwrap();
    assert_eq!(changed(&out, "cmd/b/main.go"), None);
    assert_eq!(
        changed(&out, "cmd/c/main.go"),
        Some("package main\n\nimport \"example.com/m/util\"\n\nfunc main() { util.Get() }\n")
    );
    // Without go.mod, the suffix rule still finds `example.com/m/util`.
    let out = run(&files[1..], &rename("util/util.go", "Fetch", "Get")).unwrap();
    assert!(changed(&out, "cmd/c/main.go").is_some());
}

#[test]
fn manifest_paths() {
    for (p, want) in [
        ("tsconfig.json", true),
        ("web/jsconfig.json", true),
        ("tsconfig.base.json", true),
        ("web/tsconfig.app.json", true),
        ("jsconfig.node.json", true),
        ("tsconfig.json.bak", false),
        ("package.json", false),
        ("mytsconfig.json", false),
        ("crates/a/Cargo.toml", true),
        ("go.mod", true),
        ("go.sum", false),
        ("src/Cargo.toml.bak", false),
    ] {
        assert_eq!(crate::refactor::is_manifest_path(p), want, "{p}");
    }
}

#[test]
fn tsconfig_links_name_candidates_in_tsc_order() {
    let links = |path: &str, text: &str| crate::refactor::tsconfig_links(path, text);
    let cases: &[(&str, &str, &str, Vec<Vec<&str>>)] = &[
        (
            "relative extends, any name, `.json` optional",
            "app/tsconfig.json",
            r#"{"extends": "../configs/base"}"#,
            vec![vec![
                "configs/base",
                "configs/base.json",
                "configs/base/tsconfig.json",
            ]],
        ),
        (
            "package extends: node_modules at and above the config",
            "web/tsconfig.json",
            r#"{"extends": "@org/cfg/base.json"}"#,
            vec![vec![
                "web/node_modules/@org/cfg/base.json",
                "node_modules/@org/cfg/base.json",
            ]],
        ),
        (
            "array extends, then references (a file or a directory)",
            "tsconfig.json",
            // JSONC: comments and trailing commas are fine.
            r#"{
                // bases
                "extends": ["./a.json", "./b.json",],
                "references": [{"path": "./lib.json"}, {"path": "./pkg"}],
            }"#,
            vec![
                vec!["a.json"],
                vec!["b.json"],
                vec!["lib.json", "lib.json/tsconfig.json"],
                vec!["pkg/tsconfig.json"],
            ],
        ),
        (
            "escapes the repository, absolute or empty: nothing",
            "tsconfig.json",
            r#"{"extends": ["../up.json", "/abs.json", ""], "references": [{"path": "../x"}]}"#,
            vec![],
        ),
        ("does not parse", "tsconfig.json", "{ nope", vec![]),
        (
            "not JSON",
            "Cargo.toml",
            r#"{"extends": "./a.json"}"#,
            vec![],
        ),
    ];
    for (name, path, text, want) in cases {
        assert_eq!(&links(path, text), want, "{name}");
    }
}

// ---- tsconfig `extends` and project references ---------------------------

/// `(importer, specifier, resolved file)` rows against one project.
fn assert_resolves(p: &Project, cases: &[(&str, &str, Option<&str>)]) {
    for (importer, spec, want) in cases {
        assert_eq!(
            p.ts_resolve(importer, spec).as_deref(),
            *want,
            "{importer} imports {spec}"
        );
    }
}

const SOURCES: &[(&str, &str)] = &[
    ("src/lib.ts", ""),
    ("shared/lib.ts", ""),
    ("app/src/lib.ts", ""),
    ("app/lib.ts", ""),
];

fn with_sources<'a>(configs: &[(&'a str, &'a str)]) -> Project {
    let mut all = configs.to_vec();
    all.extend_from_slice(SOURCES);
    project(&all)
}

#[test]
fn tsconfig_extends_inherits_paths() {
    // (configs, importer, specifier, resolved file)
    type Row<'a> = (&'a [(&'a str, &'a str)], &'a str, &'a str, Option<&'a str>);
    let rows: &[Row] = &[
        // `paths` from the base, relative to the base (no baseUrl);
        // `.json` may be left out of `extends`
        (
            &[
                (
                    "app/tsconfig.json",
                    r#"{"extends": "../config/tsconfig.base"}"#,
                ),
                (
                    "config/tsconfig.base.json",
                    r#"{"compilerOptions": {"paths": {"@/*": ["../shared/*"]}}}"#,
                ),
            ],
            "app/main.ts",
            "@/lib",
            Some("shared/lib"),
        ),
        // the child's baseUrl re-roots the inherited `paths`
        (
            &[
                (
                    "app/tsconfig.json",
                    r#"{"extends": "../tsconfig.base.json", "compilerOptions": {"baseUrl": "src"}}"#,
                ),
                (
                    "tsconfig.base.json",
                    r#"{"compilerOptions": {"paths": {"@/*": ["./*"]}}}"#,
                ),
            ],
            "app/main.ts",
            "@/lib",
            Some("app/src/lib"),
        ),
        // an inherited baseUrl stays relative to the base
        (
            &[
                (
                    "app/tsconfig.json",
                    r#"{"extends": "../tsconfig.base.json"}"#,
                ),
                (
                    "tsconfig.base.json",
                    r#"{"compilerOptions": {"baseUrl": "src", "paths": {"@/*": ["./*"]}}}"#,
                ),
            ],
            "app/main.ts",
            "@/lib",
            Some("src/lib"),
        ),
        // `${configDir}` is the extending config's directory
        (
            &[
                (
                    "app/tsconfig.json",
                    r#"{"extends": "../tsconfig.base.json"}"#,
                ),
                (
                    "tsconfig.base.json",
                    r#"{"compilerOptions": {"paths": {"@/*": ["${configDir}/src/*"]}}}"#,
                ),
            ],
            "app/main.ts",
            "@/lib",
            Some("app/src/lib"),
        ),
        // the child's own `paths` replace the inherited ones whole
        (
            &[
                (
                    "tsconfig.json",
                    r#"{"extends": "./tsconfig.base.json", "compilerOptions": {"paths": {"~/*": ["src/*"]}}}"#,
                ),
                (
                    "tsconfig.base.json",
                    r#"{"compilerOptions": {"paths": {"@/*": ["shared/*"]}}}"#,
                ),
            ],
            "main.ts",
            "@/lib",
            None,
        ),
        // an array: the later base wins
        (
            &[
                (
                    "tsconfig.json",
                    r#"{"extends": ["./tsconfig.a.json", "./tsconfig.b.json"]}"#,
                ),
                (
                    "tsconfig.a.json",
                    r#"{"compilerOptions": {"paths": {"@/*": ["src/*"]}}}"#,
                ),
                (
                    "tsconfig.b.json",
                    r#"{"compilerOptions": {"paths": {"@/*": ["shared/*"]}}}"#,
                ),
            ],
            "main.ts",
            "@/lib",
            Some("shared/lib"),
        ),
        // a chain three deep
        (
            &[
                ("tsconfig.json", r#"{"extends": "./tsconfig.1.json"}"#),
                (
                    "tsconfig.1.json",
                    r#"{"extends": "./config/tsconfig.2.json"}"#,
                ),
                (
                    "config/tsconfig.2.json",
                    r#"{"compilerOptions": {"baseUrl": "..", "paths": {"@/*": ["src/*"]}}}"#,
                ),
            ],
            "main.ts",
            "@/lib",
            Some("src/lib"),
        ),
        // a package base, found only if its file was given
        (
            &[
                ("tsconfig.json", r#"{"extends": "@org/tsconfig/base.json"}"#),
                (
                    "node_modules/@org/tsconfig/base.json",
                    r#"{"compilerOptions": {"paths": {"@/*": ["${configDir}/src/*"]}}}"#,
                ),
            ],
            "main.ts",
            "@/lib",
            Some("src/lib"),
        ),
        // a base that is missing (or a package not given) is skipped: the
        // config's own options still count
        (
            &[(
                "tsconfig.json",
                r#"{"extends": ["@tsconfig/node20", "./nope.json"], "compilerOptions": {"paths": {"@/*": ["src/*"]}}}"#,
            )],
            "main.ts",
            "@/lib",
            Some("src/lib"),
        ),
        // a base that does not parse is skipped too
        (
            &[
                (
                    "tsconfig.json",
                    r#"{"extends": "./tsconfig.base.json", "compilerOptions": {"paths": {"@/*": ["src/*"]}}}"#,
                ),
                ("tsconfig.base.json", "{ nope"),
            ],
            "main.ts",
            "@/lib",
            Some("src/lib"),
        ),
        // a base-only file is not discovered by walking up
        (
            &[(
                "tsconfig.base.json",
                r#"{"compilerOptions": {"paths": {"@/*": ["src/*"]}}}"#,
            )],
            "main.ts",
            "@/lib",
            None,
        ),
    ];
    for (i, (configs, importer, spec, want)) in rows.iter().enumerate() {
        let p = with_sources(configs);
        assert_eq!(
            p.ts_resolve(importer, spec).as_deref(),
            *want,
            "row {i}: {importer} imports {spec}"
        );
    }
}

#[test]
fn tsconfig_extends_loops_and_deep_chains_are_dropped() {
    let alias = r#""compilerOptions": {"paths": {"@/*": ["src/*"]}}"#;
    // a config that extends itself, and two that extend each other
    let own = format!(r#"{{"extends": "./tsconfig.json", {alias}}}"#);
    let a = format!(r#"{{"extends": "./tsconfig.b.json", {alias}}}"#);
    for configs in [
        vec![("tsconfig.json", own.as_str())],
        vec![
            ("tsconfig.json", a.as_str()),
            ("tsconfig.b.json", r#"{"extends": "./tsconfig.json"}"#),
        ],
    ] {
        let p = with_sources(&configs);
        assert_eq!(p.ts_resolve("main.ts", "@/lib"), None, "{configs:?}");
    }

    // A chain of `n` configs: tsconfig.json -> c1 -> ... -> c<n-1>, the
    // alias in the last one.
    let chain = |n: usize| -> Vec<(String, String)> {
        (0..n)
            .map(|i| {
                let path = if i == 0 {
                    "tsconfig.json".to_string()
                } else {
                    format!("c{i}.json")
                };
                let text = if i + 1 == n {
                    format!("{{{alias}}}")
                } else {
                    format!(r#"{{"extends": "./c{}.json"}}"#, i + 1)
                };
                (path, text)
            })
            .collect()
    };
    let resolve = |files: &[(String, String)]| {
        let mut all: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        all.extend_from_slice(SOURCES);
        project(&all).ts_resolve("main.ts", "@/lib")
    };
    assert_eq!(
        resolve(&chain(tsconfig::MAX_EXTENDS_DEPTH)).as_deref(),
        Some("src/lib")
    );
    assert_eq!(resolve(&chain(tsconfig::MAX_EXTENDS_DEPTH + 1)), None);
    assert_eq!(resolve(&chain(500)), None);

    // A wide diamond (each level extends both configs of the next) stays
    // cheap: every config is merged once.
    let mut diamond: Vec<(String, String)> = vec![(
        "tsconfig.json".into(),
        r#"{"extends": ["./l1a.json", "./l1b.json"]}"#.into(),
    )];
    for lvl in 1..14 {
        for side in ["a", "b"] {
            let text = if lvl == 13 {
                format!("{{{alias}}}")
            } else {
                format!(
                    r#"{{"extends": ["./l{n}a.json", "./l{n}b.json"]}}"#,
                    n = lvl + 1
                )
            };
            diamond.push((format!("l{lvl}{side}.json"), text));
        }
    }
    assert_eq!(resolve(&diamond).as_deref(), Some("src/lib"));
}

#[test]
fn malformed_tsconfigs_do_not_panic() {
    for text in [
        r#"{"extends": 7}"#,
        r#"{"extends": [null, 1, "", "/abs.json", "../../../up.json"]}"#,
        r#"{"references": {"path": "x"}}"#,
        r#"{"references": [1, {"path": 2}, {"path": "../../.."}, {"nope": "x"}]}"#,
        r#"{"compilerOptions": 3}"#,
        r#"{"compilerOptions": {"paths": [1], "baseUrl": "."}}"#,
        r#"{"compilerOptions": {"paths": {"@/*": "src/*", "a/**/b/*": ["x"]}}}"#,
        r#"{"include": [1, "***", "**/**/**/**/**/**/**/**/**/**/**/**/x"], "exclude": "src", "files": [null]}"#,
        r#"{"compilerOptions": {"baseUrl": "../../.."}}"#,
        "[]",
        "null",
        "",
    ] {
        let p = with_sources(&[("tsconfig.json", text)]);
        let _ = p.ts_resolve("main.ts", "@/lib");
        let _ = p.ts_resolve("a/b/c/d/e/f/g/h/i/j/k.ts", "x");
    }
}

#[test]
fn tsconfig_project_references() {
    // Vite style: the root config owns no file and references the app
    // config, which holds the aliases.
    let vite = with_sources(&[
        (
            "tsconfig.json",
            r#"{"files": [], "references": [{"path": "./tsconfig.node.json"}, {"path": "./tsconfig.app.json"}]}"#,
        ),
        (
            "tsconfig.node.json",
            r#"{"include": ["vite.config.ts"], "compilerOptions": {"paths": {"@/*": ["shared/*"]}}}"#,
        ),
        (
            "tsconfig.app.json",
            r#"{"extends": "./tsconfig.base.json", "include": ["src"], "exclude": ["src/**/*.test.ts"]}"#,
        ),
        (
            "tsconfig.base.json",
            r#"{"compilerOptions": {"paths": {"@/*": ["./src/*"]}}}"#,
        ),
    ]);
    assert_resolves(
        &vite,
        &[
            ("src/main.ts", "@/lib", Some("src/lib")),
            ("src/deep/x.tsx", "@/lib", Some("src/lib")),
            ("vite.config.ts", "@/lib", Some("shared/lib")),
            // excluded from the app project, owned by nothing: the nearest
            // config (no aliases) applies
            ("src/a.test.ts", "@/lib", None),
            ("other/x.ts", "@/lib", None),
        ],
    );

    // A monorepo solution: references name directories, and the nested
    // `tsconfig.json` is also found by walking up.
    let mono = with_sources(&[
        (
            "tsconfig.json",
            r#"{"files": [], "references": [{"path": "app"}, {"path": "./tools/"}]}"#,
        ),
        (
            "app/tsconfig.json",
            r##"{"compilerOptions": {"baseUrl": ".", "paths": {"#/*": ["src/*"]}}}"##,
        ),
        (
            "tools/tsconfig.json",
            r##"{"include": ["*.ts"], "compilerOptions": {"paths": {"#/*": ["../shared/*"]}}}"##,
        ),
    ]);
    assert_resolves(
        &mono,
        &[
            ("app/main.ts", "#/lib", Some("app/src/lib")),
            ("app/main.ts", "lib", Some("app/lib")),
            ("tools/gen.ts", "#/lib", Some("shared/lib")),
            // not taken in by `tools/*.ts` and by no reference: the
            // nearest config still applies, as before references were read
            ("tools/sub/gen.ts", "#/lib", Some("shared/lib")),
        ],
    );

    // A config that owns the file wins over its references; references
    // that loop end the search.
    let loops = with_sources(&[
        (
            "tsconfig.json",
            r#"{"include": ["src/**/*.ts"], "references": [{"path": "./tsconfig.a.json"}], "compilerOptions": {"paths": {"@/*": ["src/*"]}}}"#,
        ),
        (
            "tsconfig.a.json",
            r#"{"include": ["**/*"], "references": [{"path": "./tsconfig.json"}], "compilerOptions": {"paths": {"@/*": ["shared/*"]}}}"#,
        ),
    ]);
    assert_resolves(
        &loops,
        &[
            ("src/main.ts", "@/lib", Some("src/lib")),
            ("main.ts", "@/lib", Some("shared/lib")),
        ],
    );
    let cycle = with_sources(&[
        (
            "tsconfig.json",
            r#"{"files": [], "references": [{"path": "./tsconfig.a.json"}]}"#,
        ),
        (
            "tsconfig.a.json",
            r#"{"files": ["x.ts"], "references": [{"path": "./tsconfig.json"}, {"path": "./tsconfig.a.json"}]}"#,
        ),
    ]);
    assert_resolves(&cycle, &[("main.ts", "@/lib", None)]);
}

#[test]
fn extended_and_referenced_aliases_are_renamed() {
    let files = [
        (
            "tsconfig.json",
            r#"{"files": [], "references": [{"path": "./tsconfig.app.json"}]}"#,
        ),
        (
            "tsconfig.app.json",
            r#"{"extends": "./config/tsconfig.base.json", "include": ["src"]}"#,
        ),
        (
            "config/tsconfig.base.json",
            r#"{"compilerOptions": {"baseUrl": "..", "paths": {"@/*": ["src/*"]}}}"#,
        ),
        (
            "src/lib.ts",
            "export function foo(a: number) {\n  return a;\n}\n",
        ),
        ("src/app/main.ts", "import { foo } from '@/lib';\nfoo(1);\n"),
    ];
    let out = run(&files, &rename("src/lib.ts", "foo", "bar")).unwrap();
    assert_eq!(
        changed(&out, "src/app/main.ts"),
        Some("import { bar } from '@/lib';\nbar(1);\n")
    );
    // Without the base config the alias is unknown, so not followed.
    let without: Vec<_> = files
        .iter()
        .filter(|(p, _)| !p.starts_with("config/"))
        .copied()
        .collect();
    let out = run(&without, &rename("src/lib.ts", "foo", "bar")).unwrap();
    assert_eq!(changed(&out, "src/app/main.ts"), None);
}
