//! A string one side removes from a TypeScript union that the other side starts
//! to use with `satisfies` or as a method's argument (bead yonk-1lp83.133), also
//! when the function or class is in a file neither side changed (bead
//! yonk-1lp83.239).
use std::cell::RefCell;
use std::collections::BTreeSet;
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that removes the string, and
/// that of the side that adds the use.
type File<'a> = (&'a str, [&'a str; 3]);

const M: &str = "export type Mode = 'fast' | 'slow' | 'auto';\n";
const M_LESS: &str = "export type Mode = 'fast' | 'auto';\n";
const MODE: File = ("m.ts", [M, M_LESS, M]);
const SATISFIES: &str = "function g() {\n  return 'slow' satisfies Mode;\n}";
const METHOD: &str = "function g(k: K) {\n  return k.run('slow');\n}";
const PAD: &str = "\nfunction pad() {\n  one();\n  two();\n}\n\n";

/// Git's clean merge of `files`, checked with the string removed by `side`.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    findings_in(name, files, side, None)
}

/// [`findings`], with `repo` for the files the merge did not change.
fn findings_in(
    name: &str,
    files: &[File],
    side: MergeSide,
    repo: Option<&dyn RepoFiles>,
) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, remover, user])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*remover, *user),
                MergeSide::Theirs => (*user, *remover),
            };
            let merged = merge_lines(base, ours, theirs, &Labels::default());
            assert!(merged.is_clean(), "{name}: conflicts\n{}", merged.text);
            (*path, [*base, ours, theirs], merged.text)
        })
        .collect();
    let versions: Vec<FileVersions> = merged
        .iter()
        .map(|(path, [base, ours, theirs], merged)| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

/// Every version parses: without this a silent case could pass by accident.
fn assert_parses(name: &str, files: &[File]) {
    for (path, versions) in files {
        let lang = Language::from_path(std::path::Path::new(path)).unwrap();
        for text in versions {
            assert!(parse_entities(lang, text).is_ok(), "{name}\n{text}");
        }
    }
}

/// Exactly one finding in both side orders: `"slow"` left `Mode`, and the other
/// side added `added` in `path`.
fn assert_found(name: &str, files: &[File], path: &str, added: &str) {
    assert_parses(name, files);
    for (side, label, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "Mode".to_string(),
            side: Some(side),
            message: format!(
                "{label} removed `\"slow\"` from `Mode`, but {other} added `{added}`"
            ),
        };
        assert_eq!(findings(name, files, side), [want], "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let mut found = findings(name, files, side);
        found.retain(|f| f.kind == FindingKind::MissingField);
        assert_eq!(found, [], "{name}");
    }
}

/// `added` in a file that imports `Mode` from `m.ts`.
fn importing(added: &str) -> String {
    format!("import {{ Mode }} from './m';\n{added}\n")
}

/// The same, with a class `K` whose method `run` takes a `Mode`.
fn with_class(added: &str) -> String {
    importing(&format!("class K {{\n  run(m: Mode) {{}}\n}}\n{added}"))
}

/// `ts-union-method-arg` gets `k.ts` as a file of the merge here. `yonk check`
/// only has it in the repository: see [`method_of_a_class_in_an_unchanged_file`].
#[test]
fn bead_cases() {
    let m = "export type M = 'fast' | 'slow';\n";
    let a = ("a.ts", [m, "export type M = 'fast';\n", m]);
    let k = "import { M } from './a';\nexport class K {\n  run(m: M) {\n    return m;\n  }\n}\n";
    let base = "export const u = 0;\n";
    let satisfies = "import { M } from './a';\nexport const u = 'slow' satisfies M;\n";
    let method = "import { K } from './k';\nexport function g(k: K) {\n  return k.run('slow');\n}\n";
    for (name, files, added) in [
        (
            "ts-union-satisfies",
            vec![a, ("u.ts", [base, base, satisfies])],
            "'slow' satisfies M",
        ),
        (
            "ts-union-method-arg",
            vec![a, ("k.ts", [k; 3]), ("u.ts", [base, base, method])],
            "k.run('slow')",
        ),
    ] {
        assert_parses(name, &files);
        for (side, label, other) in [
            (MergeSide::Ours, "ours", "theirs"),
            (MergeSide::Theirs, "theirs", "ours"),
        ] {
            let want = Finding {
                path: Some("u.ts".to_string()),
                kind: FindingKind::MissingField,
                symbol: "M".to_string(),
                side: Some(side),
                message: format!("{label} removed `\"slow\"` from `M`, but {other} added `{added}`"),
            };
            assert_eq!(findings(name, &files, side), [want], "{name}");
        }
    }
}

/// A repository with files that the merge did not change. It notes each path it
/// is asked for.
struct Unchanged<'a> {
    files: Vec<(&'a str, &'a str)>,
    asked: RefCell<Vec<String>>,
}

impl<'a> Unchanged<'a> {
    fn new(files: &[(&'a str, &'a str)]) -> Self {
        Unchanged {
            files: files.to_vec(),
            asked: RefCell::default(),
        }
    }
}

impl RepoFiles for Unchanged<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.asked.borrow_mut().extend_from_slice(paths);
        let text = |p: &String| {
            let file = self.files.iter().find(|(path, _)| path == p)?;
            Some(file.1.to_string())
        };
        paths.iter().map(text).collect()
    }
}

/// `ts-union-method-arg` as `yonk check` runs it: `k.ts`, which neither side
/// changed, is only in the repository.
#[test]
fn method_of_a_class_in_an_unchanged_file() {
    let m = "export type M = 'fast' | 'slow';\n";
    let less = "export type M = 'fast';\n";
    let k = "import { M } from './a';\nexport class K {\n  run(m: M) {\n    return m;\n  }\n}\n";
    let base = "export const u = 0;\n";
    let user = "import { K } from './k';\nexport function g(k: K) {\n  return k.run('slow');\n}\n";
    let repo = Unchanged::new(&[("k.ts", k)]);
    let file = |path, base, ours, theirs, merged| FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    };
    for (side, files, message) in [
        (
            MergeSide::Ours,
            [
                file("a.ts", m, less, m, less),
                file("u.ts", base, base, user, user),
            ],
            "ours removed `\"slow\"` from `M`, but theirs added `k.run('slow')`",
        ),
        (
            MergeSide::Theirs,
            [
                file("a.ts", m, m, less, less),
                file("u.ts", base, user, base, user),
            ],
            "theirs removed `\"slow\"` from `M`, but ours added `k.run('slow')`",
        ),
    ] {
        let want = Finding {
            path: Some("u.ts".to_string()),
            kind: FindingKind::MissingField,
            symbol: "M".to_string(),
            side: Some(side),
            message: message.to_string(),
        };
        assert_eq!(check_merge_in(&files, &repo), [want]);
    }
}

/// An unchanged file with the class `K` and the function `run`.
const LIB: &str = "import { Mode } from './m';\nexport class K {\n  run(m: Mode) {}\n}\n\
                   export function run(m: Mode) {}\n";
const CALL: &str = "import { K } from './k';\nconst g = (k: K) => k.run('slow');\n";
const CALL_FUNCTION: &str = "import { run } from './k';\nrun('slow');\n";

/// One finding for each of `added`, by path and use, in both side orders, with
/// `unchanged` in the repository. No path is asked for twice.
fn assert_found_in(name: &str, files: &[File], unchanged: &[(&str, &str)], added: &[(&str, &str)]) {
    assert_parses(name, files);
    for (side, label, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let repo = Unchanged::new(unchanged);
        let found = findings_in(name, files, side, Some(&repo));
        let found: Vec<_> = found
            .into_iter()
            .map(|f| (f.path.unwrap_or_default(), f.kind, f.symbol, f.message))
            .collect();
        let want: Vec<_> = added
            .iter()
            .map(|(path, shown)| {
                let message = format!(
                    "{label} removed `\"slow\"` from `Mode`, but {other} added `{shown}`"
                );
                let kind = FindingKind::MissingField;
                (path.to_string(), kind, "Mode".to_string(), message)
            })
            .collect();
        assert_eq!(found, want, "{name}");
        let asked = repo.asked.into_inner();
        let once: BTreeSet<&String> = asked.iter().collect();
        assert_eq!(once.len(), asked.len(), "{name}: {asked:?}");
    }
}

/// No finding in both side orders. Returns the paths asked for.
fn assert_silent_in(name: &str, files: &[File], unchanged: &[(&str, &str)]) -> Vec<String> {
    let mut asked = Vec::new();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let repo = Unchanged::new(unchanged);
        let mut found = findings_in(name, files, side, Some(&repo));
        found.retain(|f| f.kind == FindingKind::MissingField);
        assert_eq!(found, [], "{name}");
        asked.extend(repo.asked.into_inner());
    }
    asked
}

#[test]
fn reported_in_an_unchanged_file() {
    let run = "k.run('slow')";
    let alias = CALL.replace("{ K }", "{ K as X }").replace("k: K", "k: X");
    let function_alias = "import { run as go } from './k';\ngo('slow');\n";
    let script = CALL.replace("./k", "./k.js");
    let index = CALL.replace("./k", "./k/index");
    let index_lib = LIB.replace("./m", "../m");
    let object = "import { Mode } from './m';\ninterface O { mode: Mode }\n\
                  export function run(o: O) {}\n";
    let object_call = "import { run } from './k';\nrun({ mode: 'slow' });\n";
    #[rustfmt::skip]
    let table = [
        ("class", CALL, "k.ts", LIB, run),
        ("function", CALL_FUNCTION, "k.ts", LIB, "run('slow')"),
        ("class alias", &alias, "k.ts", LIB, run),
        ("function alias", function_alias, "k.ts", LIB, "go('slow')"),
        ("tsx", CALL, "k.tsx", LIB, run),
        ("written as .js", &script, "k.ts", LIB, run),
        ("directory", CALL, "k/index.ts", &index_lib, run),
        ("index", &index, "k/index.ts", &index_lib, run),
        ("object argument", object_call, "k.ts", object, "mode: 'slow'"),
    ];
    for (name, call, path, lib, shown) in table {
        let files = [MODE, ("b.ts", ["", "", call])];
        assert_found_in(name, &files, &[(path, lib)], &[("b.ts", shown)]);
        // Without a repository, the file is unknown.
        assert_silent(name, &files);
    }
    // The union in an index file that nothing stands before.
    let files = [("m/index.ts", [M, M_LESS, M]), ("b.ts", ["", "", CALL])];
    assert_found_in("union index", &files, &[("k.ts", LIB)], &[("b.ts", run)]);
}

#[test]
fn reads_a_file_once() {
    let both = "import { K, run } from './k';\nconst g = (k: K) => k.run('slow');\nrun('slow');\n";
    let up = CALL.replace("./k", "../k");
    let files = [
        MODE,
        ("b.ts", ["", "", both]),
        ("c.ts", ["", "", CALL]),
        ("d/e.ts", ["", "", &up]),
    ];
    let run = "k.run('slow')";
    let added = [
        ("b.ts", run),
        ("b.ts", "run('slow')"),
        ("c.ts", run),
        ("d/e.ts", run),
    ];
    assert_found_in("three importers", &files, &[("k.ts", LIB)], &added);
}

#[test]
fn reads_nothing_without_a_new_call() {
    let more = M.replace(";", " | 'new';");
    let edited = format!("{CALL}{PAD}");
    let fast = CALL.replace("'slow'", "'fast'");
    let kept = ("m.ts", [M; 3]);
    let new = ("b.ts", ["", "", CALL]);
    #[rustfmt::skip]
    let table: [(&str, Vec<File>); 8] = [
        ("no string lost", vec![kept, new]),
        ("a string added", vec![("m.ts", [M, &more, M]), new]),
        ("no use", vec![MODE, ("b.ts", ["", "", &fast])]),
        ("an old use", vec![MODE, ("b.ts", [CALL, CALL, &edited])]),
        ("a use on both sides", vec![MODE, ("b.ts", ["", CALL, CALL])]),
        ("a use by the remover", vec![MODE, ("b.ts", ["", CALL, ""])]),
        ("silenced", vec![MODE, ("b.ts", ["", "", "import { run } from './k';\n// @ts-ignore\nrun('slow');\n"])]),
        ("no import", vec![MODE, ("b.ts", ["", "", "run('slow');\n"])]),
    ];
    for (name, files) in table {
        assert_parses(name, &files);
        let asked = assert_silent_in(name, &files, &[("k.ts", LIB)]);
        assert_eq!(asked, [""; 0], "{name}");
    }
    // The class is in the merge.
    let files = [MODE, ("k.ts", [LIB; 3]), new];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let repo = Unchanged::new(&[]);
        let found = findings_in("in the merge", &files, side, Some(&repo));
        assert_eq!(found.len(), 1);
        assert_eq!(repo.asked.into_inner(), [""; 0]);
    }
}

#[test]
fn not_flagged_ambiguous_paths() {
    let files = [MODE, ("b.ts", ["", "", CALL])];
    for other in [
        "k.tsx",
        "k.d.ts",
        "k.js",
        "k.jsx",
        "k.mjs",
        "k/index.ts",
        "k/index.js",
        "k/index.d.ts",
    ] {
        assert_silent_in(other, &files, &[("k.ts", LIB), (other, "export {};\n")]);
        // Also when the merge changed the other one.
        let changed = (other, ["", "export {};\n", ""]);
        assert_silent_in(other, &[files[0], files[1], changed], &[("k.ts", LIB)]);
    }
    // Another import names one of the two files, which makes that one known.
    let index = CALL.replace("./k", "./k/index");
    let lib = LIB.replace("./m", "../m");
    let files = [MODE, ("b.ts", ["", "", CALL]), ("c.ts", ["", "", &index])];
    let unchanged = [("k.ts", "export class K {}\n"), ("k/index.ts", &*lib)];
    assert_found_in("both", &files, &unchanged, &[("c.ts", "k.run('slow')")]);
}

#[test]
fn not_flagged_barrels_packages_and_aliases() {
    let files = [MODE, ("b.ts", ["", "", CALL])];
    for barrel in [
        "export { K } from './lib';\n",
        "export * from './lib';\n",
        "import { K } from './lib';\nexport { K };\n",
    ] {
        assert_silent_in(barrel, &files, &[("k.ts", barrel), ("lib.ts", LIB)]);
    }
    for source in ["k", "@/k", "~/k", "#k", "src/k", "/k", "../k"] {
        let call = CALL.replace("./k", source);
        let files = [MODE, ("b.ts", ["", "", &call])];
        let unchanged = [
            ("k.ts", LIB),
            ("src/k.ts", LIB),
            ("node_modules/k/index.ts", LIB),
        ];
        let asked = assert_silent_in(source, &files, &unchanged);
        assert_eq!(asked, [""; 0], "{source}");
    }
}

#[test]
fn not_flagged_unreadable_files() {
    let files = [MODE, ("b.ts", ["", "", CALL])];
    let broken = format!("{LIB}export function (\n");
    let large = format!("{LIB}// {}\n", "x".repeat(1024 * 1024));
    let not_exported = LIB.replace("export class", "class");
    for (name, unchanged) in [
        ("missing", vec![]),
        ("empty", vec![("k.ts", "")]),
        ("syntax error", vec![("k.ts", &*broken)]),
        ("too large", vec![("k.ts", &*large)]),
        ("JavaScript", vec![("k.js", "export class K { run(m) {} }\n")]),
        ("not exported", vec![("k.ts", &*not_exported)]),
    ] {
        assert_silent_in(name, &files, &unchanged);
    }
    /// Fewer texts than paths: which is which can't be told.
    struct Short;
    impl RepoFiles for Short {
        fn read(&self, _: &[String]) -> Vec<Option<String>> {
            vec![Some(LIB.to_string())]
        }
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings_in("short", &files, side, Some(&Short)), []);
    }
}

/// The repository may still have the old text of a file that the merge changed.
#[test]
fn not_flagged_stale_files() {
    let broken = format!("{LIB}export function (\n");
    let large = format!("{LIB}// {}\n", "x".repeat(1024 * 1024));
    for (name, text) in [("deleted", ""), ("broken", &*broken), ("too large", &large)] {
        let files = [MODE, ("b.ts", ["", "", CALL]), ("k.ts", [LIB, LIB, text])];
        assert_silent_in(name, &files, &[("k.ts", LIB)]);
    }
}

/// The class's own import may name another file than the one with the union.
#[test]
fn not_flagged_shadowed_unions() {
    let files = [("m/index.ts", [M, M_LESS, M]), ("b.ts", ["", "", CALL])];
    for other in ["m.ts", "m.tsx", "m.d.ts", "m.js"] {
        let own = "export type Mode = string;\n";
        assert_silent_in(other, &files, &[("k.ts", LIB), (other, own)]);
        // One that the merge changed.
        let changed = (other, ["", "export {};\n", ""]);
        assert_silent_in(other, &[files[0], files[1], changed], &[("k.ts", LIB)]);
    }
    // An interface that only a further unchanged file declares is unknown.
    let object = "import { O } from './o';\nexport function run(o: O) {}\n";
    let interface = "import { Mode } from './m';\nexport interface O { mode: Mode }\n";
    let call = "import { run } from './k';\nrun({ mode: 'slow' });\n";
    let files = [MODE, ("b.ts", ["", "", call])];
    assert_silent_in("far", &files, &[("k.ts", object), ("o.ts", interface)]);
}

#[test]
fn reported() {
    let run = "k.run('slow')";
    #[rustfmt::skip]
    let table = [
        // `satisfies`.
        ("satisfies", "const x = 'slow' satisfies Mode;", "'slow' satisfies Mode"),
        ("annotated too", "const x: Mode = 'slow' satisfies Mode;", "'slow' satisfies Mode"),
        ("satisfies in a call", "log('slow' satisfies Mode);", "'slow' satisfies Mode"),
        ("satisfies in a return", SATISFIES, "'slow' satisfies Mode"),
        ("cast after", "const x = 'slow' satisfies Mode as any;", "'slow' satisfies Mode"),
        ("object satisfies", "interface O { mode: Mode }\nconst o = { mode: 'slow' } satisfies O;", "mode: 'slow'"),
        // Methods.
        ("method", "class K { run(m: Mode) {} }\nfunction g(k: K) {\n  k.run('slow');\n}", run),
        ("optional chain", "class K { run(m: Mode) {} }\nfunction g(k?: K) {\n  k?.run('slow');\n}", "k?.run('slow')"),
        ("arrow", "class K { run(m: Mode) {} }\nconst g = (k: K) => k.run('slow');", run),
        ("second argument", "class K { run(n: number, m?: Mode) {} }\nconst g = (k: K) => k.run(1, 'slow');", "k.run(1, 'slow')"),
        ("object argument", "interface O { mode: Mode }\nclass K { run(o: O) {} }\nconst g = (k: K) => k.run({ mode: 'slow' });", "mode: 'slow'"),
        ("implements", "interface I { run(m: Mode): void }\nclass K implements I { run(m: Mode) {} }\nconst g = (k: K) => k.run('slow');", run),
        ("public", "class K { public run(m: Mode) {} }\nconst g = (k: K) => k.run('slow');", run),
        ("async", "class K { async run(m: Mode) {} }\nconst g = (k: K) => k.run('slow');", run),
        ("quoted name", "class K { 'run'(m: Mode) {} }\nconst g = (k: K) => k.run('slow');", run),
        ("default value", "class K { run(m: Mode = 'fast') {} }\nconst g = (k: K) => k.run('slow');", run),
        ("other members", "class K { n = 1; constructor(a: string) {} get(s: string) {} run(m: Mode) {} }\nconst g = (k: K) => k.run('slow');", run),
        ("mentioned after", "class K { run(m: Mode) {} }\nfunction g(k: K) {\n  k.run('slow');\n  k = read();\n}", run),
        ("in a nested arrow", "class K { run(m: Mode) {} }\nconst g = (k: K, a: string[]) => a.map((s) => k.run('slow'));", run),
    ];
    for (name, added, shown) in table {
        let text = importing(added);
        assert_found(name, &[MODE, ("b.ts", ["", "", &text])], "b.ts", shown);
        assert_found(name, &[MODE, ("b.tsx", ["", "", &text])], "b.tsx", shown);
    }
}

#[test]
fn reported_across_files() {
    let class = "export class K {\n  run(m: Mode) {}\n}\n";
    let lib = importing(class);
    let call = "import { K } from './lib';\nconst g = (k: K) => k.run('slow');\n";
    let alias = "import { K as X } from './lib';\nconst g = (k: X) => k.run('slow');\n";
    let ty = "import type { K } from './lib';\nconst g = (k: K) => k.run('slow');\n";
    let [base, less] = [M, M_LESS].map(|m| format!("{m}{class}"));
    for (name, text) in [("import", call), ("alias", alias), ("import type", ty)] {
        let files = [MODE, ("lib.ts", [&*lib; 3]), ("b.ts", ["", "", text])];
        assert_found(name, &files, "b.ts", "k.run('slow')");
        // The class beside the union.
        let files = [
            ("lib.ts", [&*base, &*less, &*base]),
            ("b.ts", ["", "", text]),
        ];
        assert_found(name, &files, "b.ts", "k.run('slow')");
    }
}

#[test]
fn not_flagged_satisfies() {
    #[rustfmt::skip]
    let table = [
        ("cast", "const x = 'slow' as Mode;"),
        ("const cast", "const x = 'slow' as const satisfies Mode;"),
        ("cast of an object", "interface O { mode: Mode }\nconst o = { mode: 'slow' } as O;"),
        ("wider type", "const x = 'slow' satisfies Mode | string;"),
        ("array type", "const x = ['slow'] satisfies Mode[];"),
        ("another string", "const x = 'fast' satisfies Mode;\nconst y = 'slow';"),
        ("sum", "const x = a + 'slow' satisfies Mode;"),
        ("shadowed", "function g() {\n  type Mode = string;\n  return 'slow' satisfies Mode;\n}"),
        ("type parameter", "function g<Mode>() {\n  return 'slow' satisfies Mode;\n}"),
        ("class", "class K {}\nconst x = 'slow' satisfies K;"),
        ("ts-expect-error", "// @ts-expect-error\nconst x = 'slow' satisfies Mode;"),
        ("ts-ignore", "// @ts-ignore\nconst x = 'slow' satisfies Mode;"),
    ];
    for (name, added) in table {
        let text = importing(added);
        assert_silent(name, &[MODE, ("b.ts", ["", "", &text])]);
    }
}

#[test]
fn not_flagged_unions() {
    let satisfies = importing(SATISFIES);
    let method = with_class(METHOD);
    for (name, member) in [
        ("number", "1"),
        ("string", "string"),
        ("another type", "Rest"),
        ("template", "`s${string}`"),
        ("null", "null"),
    ] {
        let base = format!("type Rest = 'x';\nexport type Mode = 'fast' | 'slow' | {member};\n");
        let less = base.replace(" | 'slow'", "");
        for text in [&satisfies, &method] {
            let files = [("m.ts", [&*base, &*less, &*base]), ("b.ts", ["", "", text])];
            assert_silent(name, &files);
        }
    }
}

#[test]
fn not_flagged_classes() {
    #[rustfmt::skip]
    let table = [
        ("overloaded", "class K { run(s: string): void; run(m: Mode): void {} }"),
        ("generic method", "class K { run<T>(m: Mode) {} }"),
        ("generic class", "class K<T = 1> { run(m: Mode) {} }"),
        ("base class", "class B { run(s: string) {} }\nclass K extends B { run(m: Mode) {} }"),
        ("inherited", "class B { run(m: Mode) {} }\nclass K extends B {}"),
        ("base class and interface", "class K extends B implements I { run(m: Mode) {} }"),
        ("abstract class", "abstract class K { run(m: Mode) {} }"),
        ("class expression", "const K = class { run(m: Mode) {} };"),
        ("static", "class K { static run(m: Mode) {} }"),
        ("static and not", "class K { static run(m: Mode) {} run(s: string) {} }"),
        ("getter", "class K { get run() { return (s: string) => s; } }"),
        ("setter", "class K { set run(m: Mode) {} }"),
        ("private", "class K { private run(m: Mode) {} }"),
        ("protected", "class K { protected run(m: Mode) {} }"),
        ("hash private", "class K { #run(m: Mode) {} }"),
        ("optional", "class K { run?(m: Mode) {} }"),
        ("field", "class K { run = (m: Mode) => m; }"),
        ("merged interface", "interface K { run(s: string): void }\nclass K { run(m: Mode) {} }"),
        ("rest parameter", "class K { run(...m: Mode[]) {} }"),
        ("this parameter", "class K { run(this: K, m: string) {} }"),
        ("wider parameter", "class K { run(m: Mode | string) {} }"),
        ("no parameter type", "class K { run(m) {} }"),
        ("no parameter", "class K { run() {} }"),
        ("another method", "class K { go(m: Mode) {} }"),
        ("interface", "interface K { run(m: Mode): void }"),
        ("function", "function K(m: Mode) {}"),
        ("undeclared", ""),
    ];
    for (name, class) in table {
        let text = importing(&format!("{class}\n{METHOD}"));
        assert_silent(name, &[MODE, ("b.ts", ["", "", &text])]);
    }
    // `k.constructor` is a `Function`: a call of it takes anything.
    let text = importing(
        "class K { constructor(m: Mode) {} }\nconst g = (k: K) => k.constructor('slow');",
    );
    assert_silent("constructor", &[MODE, ("b.ts", ["", "", &text])]);
}

#[test]
fn not_flagged_receivers() {
    #[rustfmt::skip]
    let table = [
        ("unannotated", "function g(k) {\n  k.run('slow');\n}"),
        ("wider type", "function g(k: K | L) {\n  k.run('slow');\n}"),
        ("array", "function g(k: K[]) {\n  k.run('slow');\n}"),
        ("typeof", "function g(k: typeof K) {\n  k.run('slow');\n}"),
        ("reassigned", "function g(k: K) {\n  k = read();\n  k.run('slow');\n}"),
        ("shadowed by a const", "function g(k: K) {\n  {\n    const k = read();\n    k.run('slow');\n  }\n}"),
        ("shadowed by a parameter", "const g = (k: K, a: any[]) => a.map((k) => k.run('slow'));"),
        ("shadowed by a bare parameter", "const g = (k: K, a: any[]) => a.map(k => k.run('slow'));"),
        ("instanceof", "function g(k: K) {\n  if (k instanceof Sub) k.run('slow');\n}"),
        ("for increment", "function g(k: K) {\n  for (;; k.run('slow')) {\n    if (!(k instanceof Sub)) return;\n  }\n}"),
        ("in a default value", "const g = (k: K) => (k: L, x = k.run('slow')) => x;"),
        ("spread first", "function g(k: K) {\n  k.run(...a, 'slow');\n}"),
        ("type arguments", "function g(k: K) {\n  k.run<string>('slow');\n}"),
        ("computed", "function g(k: K) {\n  k['run']('slow');\n}"),
        ("property of it", "function g(k: K) {\n  k.a.run('slow');\n}"),
        ("extra argument", "function g(k: K) {\n  k.run('fast', 'slow');\n}"),
        ("cast argument", "function g(k: K) {\n  k.run('slow' as Mode);\n}"),
        ("type parameter", "function g<K>(k: K) {\n  k.run('slow');\n}"),
        ("the class itself", "K.run('slow');"),
        ("ts-expect-error", "function g(k: K) {\n  // @ts-expect-error\n  k.run('slow');\n}"),
    ];
    for (name, added) in table {
        let text = with_class(added);
        assert_silent(name, &[MODE, ("b.ts", ["", "", &text])]);
    }
}

#[test]
fn not_flagged_across_files() {
    let call = "import { K } from './lib';\nconst g = (k: K) => k.run('slow');\n";
    let lib = importing("class K {\n  run(m: Mode) {}\n}");
    let default = lib.replace("class", "export default class");
    for (name, lib) in [("not exported", &lib), ("default export", &default)] {
        let files = [MODE, ("lib.ts", [&**lib; 3]), ("b.ts", ["", "", call])];
        assert_silent(name, &files);
    }
    assert_silent("class not given", &[MODE, ("b.ts", ["", "", call])]);
}

#[test]
fn one_side_only() {
    for text in [importing(SATISFIES), with_class(METHOD)] {
        assert_silent("both by one side", &[MODE, ("b.ts", ["", &text, ""])]);
        let kept = ("m.ts", [M; 3]);
        assert_silent("use only", &[kept, ("b.ts", ["", "", &text])]);
        assert_silent("removal only", &[MODE, ("b.ts", [&text; 3])]);
    }
}

#[test]
fn already_broken() {
    for (text, added) in [
        (importing(SATISFIES), SATISFIES),
        (with_class(METHOD), METHOD),
    ] {
        let edited = format!("{text}{PAD}");
        assert_silent("old use", &[MODE, ("b.ts", [&text, &text, &edited])]);
        assert_silent("on both sides", &[MODE, ("b.ts", ["", &text, &text])]);
        let renamed = text.replace("function g", "function renamed");
        assert_silent("renamed", &[MODE, ("b.ts", [&text, &text, &renamed])]);
        // One more of a use that the remover left behind.
        let again = format!("{edited}{}\n", added.replace("function g", "function h"));
        assert_silent("one more", &[MODE, ("b.ts", [&edited, &edited, &again])]);
    }
    let text = with_class(METHOD);
    let renamed = text.replace("k: K", "x: K").replace("k.run", "x.run");
    assert_silent("parameter", &[MODE, ("b.ts", [&text, &text, &renamed])]);
    // Only now is the parameter surely not narrowed, but the use is old.
    let base = with_class("function g(k: K) {\n  log(k);\n  return k.run('slow');\n}");
    let user = base.replace("  log(k);\n", "");
    assert_silent("mention removed", &[MODE, ("b.ts", [&base, &base, &user])]);
}

#[test]
fn the_remover_fixed_the_old_uses() {
    for (text, added, shown) in [
        (importing(SATISFIES), SATISFIES, "'slow' satisfies Mode"),
        (with_class(METHOD), METHOD, "k.run('slow')"),
    ] {
        let base = format!("{text}{PAD}");
        let fixed = base.replace("'slow'", "'fast'");
        let again = format!("{base}{}\n", added.replace("function g", "function h"));
        let files = [MODE, ("b.ts", [&*base, &*fixed, &*again])];
        assert_found("fixed", &files, "b.ts", shown);
    }
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "type Mode = 'é' | 'slow';\n'é' satisfies Mode;\n'slow' satisfies Mode;\n",
        "type Mode = 'slow';\n'é' satisfies",
        "type Mode = 'slow';\nsatisfies Mode;\n{ é: 'slow' } satisfies ;\n",
        "type Mode = 'slow';\nclass K { run(",
        "type Mode = 'é';\nclass K { run(m: Mode) {} é(é: Mode) {} }\nconst g = (é: K) => é.é('é');\n",
        "class K { (m: Mode) {} run }\nfunction g(k: K) { k.('é'); k.run('slow', ",
        "class K extends { static get run(m: Mode) {} }\nfunction g(k: K) { k.run('slow') }\n",
        "class { run(m: Mode) {} }\nfunction g(: K) { .run('slow') }\n",
    ];
    for base in texts {
        for ours in texts {
            for theirs in texts {
                check(Language::TypeScript, base, ours, theirs, ours);
                check(Language::Tsx, base, ours, theirs, theirs);
            }
        }
    }
}
