//! A `switch` on `s.kind`, or one whose `default` is `s satisfies never`, added
//! without the member the other side adds: git merges it clean and it no longer
//! compiles (bead yonk-1lp83.297).
use std::cell::RefCell;
use yonk_core::checks::{
    check, check_merge, check_merge_in, is_in_dir, FileVersions, Finding, FindingKind, MergeSide,
    RepoFiles, MAX_FILE_BYTES,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that adds the member, and
/// that of the side that adds the switch.
type File<'a> = (&'a str, [&'a str; 3]);

const S: &str = "export type S = { kind: \"a\"; n: number } | { kind: \"b\"; m: number };\n";
const S_C: &str = "export type S = { kind: \"a\"; n: number } | { kind: \"b\"; m: number } | \
                   { kind: \"c\"; k: number };\n";
const L: &str = "export type S = \"a\" | \"b\";\n";
const L_C: &str = "export type S = \"a\" | \"b\" | \"c\";\n";
const N: &str =
    "export function never(x: never): never {\n  throw new Error(String(x));\n}\n";
/// The unchanged start of the file that uses the type.
const Z: &str = "import { S } from \"./a\";\nimport { never } from \"./n\";\n\n\
                 export function z(): number {\n  return 0;\n}\n";
/// The clauses of a switch that is complete before the merge.
const OLD: &str = "case 'a': return 1;\ncase 'b': return 2;";
const CALL: &str = "default: return never(s);";
const SATISFIES: &str = "default: s satisfies never; return 3;";
const FOUND: &str =
    "added `\"c\"` to `S`, but {} added a `switch` with a `never` check that lacks it";

/// The unchanged files of a repository, by path. It records what it is asked.
#[derive(Default)]
struct Repo<'a> {
    files: Vec<(&'a str, &'a str)>,
    /// A file that can be read, but is not listed: a changed one that is in
    /// conflict.
    unlisted: Option<&'a str>,
    /// A directory whose files are unknown.
    unknown: Option<&'a str>,
    listed: RefCell<Vec<String>>,
    read: RefCell<Vec<String>>,
}

impl<'a> Repo<'a> {
    fn of(files: &[(&'a str, &'a str)]) -> Self {
        Repo {
            files: files.to_vec(),
            ..Repo::default()
        }
    }
}

impl RepoFiles for Repo<'_> {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.listed.borrow_mut().push(dir.to_string());
        let paths = self.files.iter().map(|(path, _)| *path);
        let here = paths.filter(|p| is_in_dir(p, dir) && self.unlisted != Some(*p));
        (self.unknown != Some(dir)).then(|| here.map(str::to_string).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.read.borrow_mut().extend_from_slice(paths);
        let text = |path: &String| self.files.iter().find(|(p, _)| p == path);
        paths
            .iter()
            .map(|path| text(path).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// Git's clean merge of `files`, checked with the member added by `side`.
fn findings(name: &str, files: &[File], side: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, member, switch])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*member, *switch),
                MergeSide::Theirs => (*switch, *member),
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

/// Exactly one finding in both side orders, in `path` and with `rest` after the
/// side's name (`{}` is the other side).
fn assert_found(name: &str, files: &[File], path: &str, symbol: &str, rest: &str) {
    assert_found_in(name, files, None, path, symbol, rest);
}

/// [`assert_found`] with the unchanged files of `repo`.
fn assert_found_in(
    name: &str,
    files: &[File],
    repo: Option<&Repo>,
    path: &str,
    symbol: &str,
    rest: &str,
) {
    assert_parses(name, files);
    for (side, label, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!("{label} {}", rest.replace("{}", other)),
        };
        assert_eq!(findings(name, files, side, repo), [want], "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    assert_silent_in(name, files, None);
}

/// [`assert_silent`] with the unchanged files of `repo`.
fn assert_silent_in(name: &str, files: &[File], repo: Option<&Repo>) {
    assert_parses(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let mut found = findings(name, files, side, repo);
        found.retain(|f| f.kind == FindingKind::MissingField);
        assert_eq!(found, [], "{name}");
    }
}

/// `Z` and a function with the parameter `parameter` and a switch on `subject`.
fn user(parameter: &str, subject: &str, clauses: &str, default: &str) -> String {
    format!(
        "{Z}\nexport function f({parameter}) {{\nswitch ({subject}) {{\n{clauses}\n{default}\n}}\n}}\n"
    )
}

/// The files of the merge: the type, the function `never` and the user.
fn files<'a>(ty: [&'a str; 2], never: &'a str, user: [&'a str; 3]) -> [File<'a>; 3] {
    let [old, new] = ty;
    [
        ("a.ts", [old, new, old]),
        ("n.ts", [never; 3]),
        ("b.ts", user),
    ]
}

/// The added switch is found, on the line of the first of `at` after it.
fn found(name: &str, ty: [&str; 2], user: &str, at: &str) {
    let switch = user.find("switch (").unwrap();
    let offset = switch + user[switch..].find(at).unwrap();
    let line = user[..offset].matches('\n').count() + 1;
    let rest = format!("{FOUND} (line {line})");
    assert_found(name, &files(ty, N, [Z, Z, user]), "b.ts", "S", &rest);
}

fn silent(name: &str, ty: [&str; 2], user: &str) {
    assert_silent(name, &files(ty, N, [Z, Z, user]));
}

/// A switch that `base` had in a form this check can't read, made readable by
/// the side that adds it.
fn not_new(name: &str, ty: [&str; 2], base: &str, switch: &str) {
    assert_silent(name, &files(ty, N, [base, base, switch]));
}

/// The bead's `ts-never-member`, with `n.ts` among the files of the merge, and
/// as it is there: unchanged, so that only the repository reader has it.
#[test]
fn bead_member() {
    let b = format!(
        "{Z}\nexport function f(s: S): number {{\n  switch (s.kind) {{\n    case \"a\":\n      \
         return 1;\n    case \"b\":\n      return 2;\n    default:\n      return never(s);\n  }}\n}}\n"
    );
    let want = format!("{FOUND} (line 15)");
    assert_found("bead", &files([S, S_C], N, [Z, Z, &b]), "b.ts", "S", &want);
    let new_helper = [("a.ts", [S, S_C, S]), ("n.ts", ["", "", N]), ("b.ts", [Z, Z, &b])];
    assert_found("added function", &new_helper, "b.ts", "S", &want);
    let two = [("a.ts", [S, S_C, S]), ("b.ts", [Z, Z, b.as_str()])];
    let repo = Repo::of(&[("n.ts", N), ("z.ts", "")]);
    assert_found_in("n.ts is unchanged", &two, Some(&repo), "b.ts", "S", &want);
    // Once in each side order.
    assert_eq!(*repo.read.borrow(), ["n.ts", "n.ts"]);
    assert_eq!(*repo.listed.borrow(), ["", "n", "", "n"]);
    assert_silent("no reader", &two);
}

/// The user file `path` with the import `import` of the function that `default`
/// calls, checked beside the unchanged files `repo`.
fn beside(path: &'static str, import: &str, default: &str) -> (&'static str, [String; 2]) {
    let start = Z.replace("import { never } from \"./n\";", import);
    let start = match path.contains('/') {
        true => start.replace("./a", "../a"),
        false => start,
    };
    let new = user("s: S", "s.kind", OLD, default).replace(Z, &start);
    (path, [start, new])
}

/// The function that `default` calls is in an unchanged file.
#[test]
fn unchanged_function() {
    let assert_never = N.replace("function never", "function assertNever");
    let other = N.replace("function never", "function other");
    let import = "import { never } from \"./n\";";
    #[rustfmt::skip]
    let table = [
        ("b.ts", "import { assertNever } from './n';", "default: return assertNever(s);", "n.ts", &*assert_never),
        ("b.ts", "import { never } from './n.js';", CALL, "n.ts", N),
        ("b.ts", "import { never } from './n.ts';", CALL, "n.ts", N),
        ("b.ts", import, CALL, "n.tsx", N),
        ("b.ts", import, CALL, "n/index.ts", N),
        ("b.ts", "import { never } from '.';", CALL, "index.ts", N),
        ("src/b.ts", "import { never } from '../lib/n';", CALL, "lib/n.ts", N),
        ("src/b.ts", "import { never } from './n';", CALL, "src/n.ts", N),
        ("b.ts", "import { other as never } from './n';", CALL, "n.ts", &*other),
    ];
    for (path, import, default, home, text) in table {
        let name = format!("{path}: {import} {home}");
        let (path, [old, new]) = beside(path, import, default);
        // A file of a like name, or one deeper, is another one.
        let repo = Repo::of(&[(home, text), ("n.test.ts", N), ("n/deep/index.ts", N)]);
        let line = new.lines().position(|l| l == default).unwrap() + 1;
        let want = format!("{FOUND} (line {line})");
        let two = [("a.ts", [S, S_C, S]), (path, [&*old, &*old, &*new])];
        assert_found_in(&name, &two, Some(&repo), path, "S", &want);
        assert_eq!(*repo.read.borrow(), [home, home], "{name}");
    }
}

/// An unchanged file that may not hold a function whose parameter is a `never`.
#[test]
fn unchanged_function_in_doubt() {
    let b = user("s: S", "s.kind", OLD, CALL);
    let two = [("a.ts", [S, S_C, S]), ("b.ts", [Z, Z, b.as_str()])];
    let takes = |parameter: &str| N.replace("x: never", parameter);
    #[rustfmt::skip]
    let texts = [
        ("unknown", takes("x: unknown")),
        ("string", takes("x: string")),
        ("never or null", takes("x: never | null")),
        ("optional", takes("x?: never")),
        ("generic", N.replace("never(x", "never<T>(x")),
        ("overloads", format!("export function never(x: string): never;\nexport function never(x: never): never;\n{}", takes("x: any"))),
        ("not exported", N.replace("export ", "")),
        ("exported below", format!("{}export {{ never }};\n", N.replace("export ", ""))),
        ("barrel", "export * from './m';\n".to_string()),
        ("named barrel", "export { never } from './m';\n".to_string()),
        ("default export", N.replace("export ", "export default ")),
        ("syntax error", format!("{N}export function (\n")),
        ("too large", format!("{N}//{}\n", "x".repeat(MAX_FILE_BYTES))),
        ("empty", String::new()),
    ];
    for (name, text) in &texts {
        assert_silent_in(name, &two, Some(&Repo::of(&[("n.ts", text), ("m.ts", N)])));
    }
    // The same file, just small enough.
    let fits = format!("{N}//{}\n", "x".repeat(MAX_FILE_BYTES - N.len() - 3));
    let line = b.lines().position(|l| l == CALL).unwrap() + 1;
    let want = format!("{FOUND} (line {line})");
    assert_found_in("fits", &two, Some(&Repo::of(&[("n.ts", &fits)])), "b.ts", "S", &want);

    let declared = "export declare function never(x: never): never;\n";
    let more = "declare module './n' {\n  export function never(x: string): never;\n}\nexport {};\n";
    #[rustfmt::skip]
    let repos = [
        ("missing", Repo::of(&[("m.ts", N)])),
        ("two files", Repo::of(&[("n.ts", N), ("n/index.ts", N)])),
        ("two extensions", Repo::of(&[("n.ts", N), ("n.js", N)])),
        ("only a declaration file", Repo::of(&[("n.d.ts", declared)])),
        ("beside a declaration file", Repo::of(&[("n.ts", N), ("n.d.ts", declared)])),
        ("JavaScript", Repo::of(&[("n.js", "export function never(x) {}\n")])),
        ("package.json", Repo::of(&[("n/index.ts", N), ("n/package.json", "{}")])),
        ("root unknown", Repo { unknown: Some(""), ..Repo::of(&[("n.ts", N)]) }),
        ("directory unknown", Repo { unknown: Some("n"), ..Repo::of(&[("n.ts", N)]) }),
        ("not listed", Repo { unlisted: Some("n.ts"), ..Repo::of(&[("n.ts", N)]) }),
    ];
    for (name, repo) in &repos {
        assert_silent_in(name, &two, Some(repo));
    }

    let [a, user] = two;
    let repo = Repo::of(&[("n.ts", N)]);
    for (name, file) in [
        ("n.js in the merge", ("n.js", ["", "", "export function never(x) {}\n"])),
        ("n.js deleted", ("n.js", ["export function never(x) {}\n", "", "export function never(x) {}\n"])),
        ("declare module", ("m.ts", ["", "", more])),
    ] {
        assert_silent_in(name, &[a, user, file], Some(&repo));
    }
    // A package, a path alias, and a path above the root.
    for source in ["n", "@/n", "../n", "../../n"] {
        let (path, [old, new]) = beside("b.ts", &format!("import {{ never }} from '{source}';"), CALL);
        let two = [a, (path, [&*old, &*old, &*new])];
        assert_silent_in(source, &two, Some(&repo));
    }
}

/// A changed `n.ts` that doesn't parse is no reason to take `n/index.ts`.
#[test]
fn changed_function_does_not_parse() {
    let b = user("s: S", "s.kind", OLD, CALL);
    let broken = format!("{N}export function (\n");
    let version = |path, [base, ours, theirs, merged]: [&'static str; 4]| FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    };
    let files = [
        version("a.ts", [S, S_C, S, S_C]),
        FileVersions { path: "b.ts", base: Z, ours: Z, theirs: &b, merged: &b },
        FileVersions { path: "n.ts", base: N, ours: N, theirs: &broken, merged: &broken },
    ];
    let repo = Repo::of(&[("n/index.ts", N)]);
    let mut found = check_merge_in(&files, &repo);
    found.retain(|f| f.kind == FindingKind::MissingField);
    assert_eq!(found, []);
    // Without the broken file, the other one counts.
    assert_eq!(check_merge_in(&files[..2], &repo).len(), 1);
}

/// With the function in an unchanged file, the same doubts give no finding.
#[test]
fn unchanged_function_not_new_or_unclear() {
    let repo = Repo::of(&[("n.ts", N)]);
    let silent = |name: &str, ty: [&str; 2], versions: [&str; 3]| {
        let [old, new] = ty;
        let two = [("a.ts", [old, new, old]), ("b.ts", versions)];
        assert_silent_in(name, &two, Some(&repo));
    };
    let new = user("s: S, q: S", "s.kind", OLD, CALL);
    let edited = format!("{new}\nexport const y = 1;\n");
    let renamed = new.replace("function f(", "function h(");
    let method = format!("{Z}\nclass T {{\nf(s: S) {{\nswitch (s.kind) {{\n{OLD}\n{CALL}\n}}\n}}\n}}\n");
    let both = format!("{new}{}", renamed.replace(Z, ""));
    let subscript = new.replace("s.kind", "s['kind']");
    let lacks_b = new.replace("case 'b': return 2;\n", "");
    #[rustfmt::skip]
    let table = [
        ("one side did both", [Z, &new, Z]),
        ("old switch", [&new, &new, &new]),
        ("old switch edited", [&new, &new, &edited]),
        ("old switch renamed", [&new, &new, &renamed]),
        ("old switch moved", [&new, &new, &method]),
        ("beside a broken one", [&new, &new, &both]),
        ("unreadable before", [&subscript, &subscript, &new]),
        ("added incomplete", [Z, Z, &lacks_b]),
    ];
    for (name, versions) in table {
        silent(name, [S, S_C], versions);
    }
    // To another file.
    let four = [("a.ts", [S, S_C, S]), ("b.ts", [&*new, &*new, Z]), ("c.ts", ["", "", &*new])];
    assert_silent_in("moved to another file", &four, Some(&repo));

    for code in ["if (s.kind === 'c') return 0;", "if (!g(s)) return 0;", "s = q;"] {
        silent(code, [S, S_C], [Z, Z, &new.replace("switch", &format!("{code}\nswitch"))]);
    }
    let assigned = new.replace("return 1;", "s = q; return 1;");
    silent("assigned in it", [S, S_C], [Z, Z, &assigned]);

    let before = "import { T } from './t';\nexport type S = { kind: 'a' } | { kind: 'b' } | T;\n";
    let after = before.replace("| T", "| { kind: 'c' } | T");
    silent("imported part", [before, &after], [Z, Z, &new]);
    silent("no member added", [S, S], [Z, Z, &new]);
    // Only "beside a broken one" has a new switch: it takes the function to know
    // that the old one is broken.
    assert_eq!(*repo.read.borrow(), ["n.ts", "n.ts"]);
}

/// The bead's `ts-never-satisfies`.
#[test]
fn bead_satisfies() {
    let z = Z.replace("import { never } from \"./n\";\n", "");
    let b = format!(
        "{z}\nexport const f = (s: S): number => {{\n  switch (s) {{\n    case \"a\":\n      \
         return 1;\n    case \"b\":\n      return 2;\n    default:\n      s satisfies never;\n      \
         return 3;\n  }}\n}};\n"
    );
    let two = [("a.ts", [L, L_C, L]), ("b.ts", [&*z, &*z, b.as_str()])];
    assert_found("bead", &two, "b.ts", "S", &format!("{FOUND} (line 14)"));
}

#[test]
fn reported_forms() {
    #[rustfmt::skip]
    let defaults = [
        (SATISFIES, "s satisfies"),
        ("default: s satisfies never;", "s satisfies"),
        ("default: {\ns satisfies never;\nq();\nreturn 3;\n}", "s satisfies"),
        ("default: return s satisfies never;", "return s"),
        ("default: throw s satisfies never;", "throw s"),
        ("default:\n// Done.\ns satisfies /* no */ never;", "s satisfies"),
        ("default: const x: never = s; return x;", "const x"),
        ("default: {\nconst x: never = s;\nreturn x;\n}", "const x"),
        (CALL, "return never"),
        ("default: throw never(s);", "throw never"),
    ];
    for (default, at) in defaults {
        found(default, [L, L_C], &user("s: S", "s", OLD, default), at);
        found(default, [S, S_C], &user("s: S", "s.kind", OLD, default), at);
    }
    for subject in ["(s.kind)", "s /* the */ .kind"] {
        found(subject, [S, S_C], &user("s: S", subject, OLD, SATISFIES), "s satisfies");
    }
    // Other uses of the parameter in the switch.
    let uses = "case 'a': return s.n;\ncase 'b': m[s.m] = s; return 2;";
    found("uses", [S, S_C], &user("s: S", "s.kind", uses, CALL), "return never");

    let method = format!(
        "{Z}\nexport class T {{\n  m(s: S) {{\nswitch (s.kind) {{\n{OLD}\n{CALL}\n}}\n  }}\n}}\n"
    );
    found("method", [S, S_C], &method, "return never");
}

#[test]
fn reported_unions() {
    #[rustfmt::skip]
    let table = [
        ("lines", "\n  | { kind: 'a' }\n  | { kind: 'b' }", "\n  | { kind: 'c' }"),
        ("readonly", "{ readonly kind: 'a' } | { readonly kind: 'b' }", " | { readonly kind: 'c' }"),
        ("quoted name", "{ 'kind': 'a' } | { kind: 'b' }", " | { 'kind': 'c' }"),
        ("two of one kind", "{ kind: 'a' } | { kind: 'b' } | { kind: 'b'; m: 1 }", " | { kind: 'c' }"),
        ("other members", "{ kind: 'a'; n?: 1; m(): void } | { kind: 'b' }", " | { kind: 'c'; n: S[] }"),
    ];
    let switch = user("s: S", "s.kind", OLD, SATISFIES);
    for (name, old, new) in table {
        let before = format!("export type S = {old};\n");
        let after = format!("export type S = {old}{new};\n");
        found(name, [&before, &after], &switch, "s satisfies");
    }

    let before = "export type S = { v: 1 } | { v: 2 };\n";
    let after = "export type S = { v: 1 } | { v: 2 } | { v: 3 };\n";
    let numbers = user("s: S", "s.v", "case 1: case 2: return 1;", SATISFIES);
    let line = numbers.lines().position(|l| l == SATISFIES).unwrap() + 1;
    let want = format!("{} (line {line})", FOUND.replace("\"c\"", "3"));
    let numbers = files([before, after], N, [Z, Z, &numbers]);
    assert_found("numbers", &numbers, "b.ts", "S", &want);
}

/// "A `never(..)` whose parameter is not typed `never`."
#[test]
fn function_takes_more() {
    let b = user("s: S", "s.kind", OLD, CALL);
    for ty in ["unknown", "string", "never | null", "never[]"] {
        let n = format!("export function never(x: {ty}): never {{\n  throw x;\n}}\n");
        assert_silent(ty, &files([S, S_C], &n, [Z, Z, &b]));
    }
}

/// "A subject that was narrowed before the switch, or assigned in it."
#[test]
fn narrowed_or_assigned() {
    let good = user("s: S, q: S", "s.kind", OLD, SATISFIES);
    #[rustfmt::skip]
    let before = [
        "if (s.kind === 'c') return 0;",
        "if (!g(s)) return 0;",
        "s = q;",
        "s.kind = 'a';",
        "return 0;",
        // The switch is never reached, so its side doesn't compile alone.
        "while (true) g();",
        "for (;;) { g(); }",
        "for (let i = 0; ; i++) g(i);",
        "do { g(); } while (true);",
    ];
    for code in before {
        silent(code, [S, S_C], &good.replace("switch", &format!("{code}\nswitch")));
    }
    // One that ends hides nothing.
    for code in ["while (g()) g();", "for (let i = 0; i < 3; i++) g(i);", "do { g(); } while (g());"] {
        let reached = good.replace("switch", &format!("{code}\nswitch"));
        found(code, [S, S_C], &reached, "s satisfies");
    }
    #[rustfmt::skip]
    let within = [
        "s = q;", "s.kind = 'a';", "s['kind'] = 'a';", "s.n += 1;", "s.n++;", "--s.n;", "(s) = q;",
        "s!.n = 1;", "[s] = [q];", "({ s } = { s: q });", "({ q: s } = { q });", "[s.n] = [1];",
        "for (s of [q]) g();", "for (s.n of [1]) g();", "(() => { s = q; })();",
    ];
    for code in within {
        let inside = good.replace("return 1;", &format!("{code} return 1;"));
        silent(code, [S, S_C], &inside);
        let after = format!("{}{code}\n}}\n", good.strip_suffix("}\n").unwrap());
        silent(code, [S, S_C], &after);
    }
}

/// "A union whose members can't all be read, such as one with an imported part."
#[test]
fn unreadable_unions() {
    let switch = user("s: S", "s.kind", OLD, SATISFIES);
    #[rustfmt::skip]
    let members = [
        "T", "T<1>", "T['x']", "{ kind: 'd' } & T", "({ kind: 'd' })", "'d'", "null",
        "{ kind?: 'd' }", "{ kind: string }", "{ kind: 'd' | 'e' }", "{ kind: E.D }", "{ kind: true }",
        "{ kind: 'd'; kind: 'e' }", "{ kind(): 'd' }", "{ type: 'd' }", "{}",
        "{ [k: string]: 'd' }", "{ ['kind']: 'd' }", "{ kind: 'd'; (): void }",
    ];
    for member in members {
        let import = "import { T, E } from './t';\n";
        let before = format!("{import}export type S = {{ kind: 'a' }} | {{ kind: 'b' }} | {member};\n");
        let after = before.replace("{ kind: 'b' } |", "{ kind: 'b' } | { kind: 'c' } |");
        silent(member, [&before, &after], &switch);
    }
    let generic = [S, S_C].map(|s| s.replace("type S", "type S<T>"));
    silent("generic", [&generic[0], &generic[1]], &switch);
    // TypeScript narrows no object that is alone, or alike in the property.
    let one = user("s: S", "s.kind", "case 'a': return 1;", SATISFIES);
    let after = "export type S = { kind: 'a' } | { kind: 'c' };\n";
    silent("one member", ["export type S = { kind: 'a' };\n", after], &one);
    let alike = "export type S = { kind: 'a'; n: 1 } | { kind: 'a' };\n";
    silent("one kind", [alike, after], &one);
}

#[test]
fn doubt_about_the_switch() {
    let c = "case 'c': return 3;";
    #[rustfmt::skip]
    let table = [
        ("has the member", user("s: S", "s.kind", &format!("{OLD}\n{c}"), SATISFIES)),
        ("optional chain", user("s: S", "s?.kind", OLD, SATISFIES)),
        ("subscript", user("s: S", "s['kind']", OLD, SATISFIES)),
        ("deeper", user("s: S", "s.kind.kind", OLD, SATISFIES)),
        ("another property", user("s: S", "s.type", OLD, SATISFIES)),
        ("private", user("s: S", "s.#kind", OLD, SATISFIES)),
        ("no annotation", user("s", "s.kind", OLD, SATISFIES)),
        ("optional parameter", user("s?: S", "s.kind", OLD, SATISFIES)),
        ("array", user("s: S[]", "s.kind", OLD, SATISFIES)),
        ("whole object", user("s: S", "s", OLD, SATISFIES)),
        ("unreadable case", user("s: S", "s.kind", &format!("{OLD}\ncase K: return 3;"), SATISFIES)),
        ("member case", user("s: S", "s.kind", &format!("{OLD}\ncase S.c: return 3;"), SATISFIES)),
        ("falls through", user("s: S", "s.kind", "case 'a': return 1;\ncase 'b':", SATISFIES)),
        ("ts-nocheck", format!("// @ts-nocheck\n{}", user("s: S", "s.kind", OLD, SATISFIES))),
    ];
    for (name, text) in &table {
        silent(name, [S, S_C], text);
    }
    for default in [
        "default: s.kind satisfies never;",
        "default: q satisfies never;",
        "default: s satisfies unknown;",
        "default: s satisfies never[];",
        "default: (s as never) satisfies never;",
        "default: s as never;",
        "default: q(s satisfies never);",
        "default: q(); s satisfies never;",
        "default: if (q) s satisfies never;",
        "default: return never(s.kind);",
        "default: {\n// @ts-ignore\ns satisfies never;\n}",
        "default: {\n// @ts-expect-error later\ns satisfies never;\n}",
        "default: return 0;",
    ] {
        silent(default, [S, S_C], &user("s: S, q: Q", "s.kind", OLD, default));
    }
}

/// The side that adds the member fails to compile alone: the base has a check
/// that this one can't read, and the other side only rewrites it.
#[test]
fn already_broken_unreadable() {
    let new = user("s: S", "s.kind", OLD, SATISFIES);
    let lines = user("s: S", "s", OLD, SATISFIES);
    #[rustfmt::skip]
    let table = [
        ("reordered", user("s: S", "s.kind", OLD, "default: q(); s satisfies never;")),
        ("subscript", user("s: S", "s['kind']", OLD, SATISFIES)),
        ("by its return type", user("s: S", "s.kind", OLD, "").replace("s: S)", "s: S): number")),
        ("alias of never", user("s: S", "s.kind", OLD, "default: const x: Never = s;")),
        ("local", user("p: S", "s.kind", OLD, SATISFIES).replace("switch", "const s = p;\nswitch")),
        ("if and else", format!("{Z}\nexport function f(s: S) {{\nif (s.kind === 'a') return 1;\n\
            if (s.kind === 'b') return 2;\nreturn never(s);\n}}\n")),
    ];
    for (name, base) in &table {
        not_new(name, [S, S_C], base, &new);
        let renamed = new.replace("function f(", "function h(");
        not_new(&format!("{name}, renamed"), [S, S_C], base, &renamed);
        let method = format!("{Z}\nclass T {{\nf(s: S) {{\nswitch (s.kind) {{\n{OLD}\n{SATISFIES}\n}}\n}}\n}}\n");
        not_new(&format!("{name}, now a method"), [S, S_C], base, &method);

        // Moved to another file, under its name or a new one.
        for moved in [&new, &renamed] {
            let [a, n, _] = files([S, S_C], N, [Z; 3]);
            let four = [a, n, ("b.ts", [base, base, Z]), ("c.ts", ["", "", moved.as_str()])];
            assert_silent(&format!("{name}, moved"), &four);
        }
        // Taken out of a function that stays.
        let kept = format!("{Z}\nexport function f(s: S) {{\nreturn h(s);\n}}\n");
        let split = renamed.replace(Z, &kept);
        not_new(&format!("{name}, taken out"), [S, S_C], base, &split);
    }
    for base in [
        user("s: S", "s", OLD, "default: q(); s satisfies never;"),
        user("s: S", "s", OLD, "").replace("s: S)", "s: S): number"),
        user("s: S", "s", OLD, "default: const x: Never = s;"),
    ] {
        not_new(&base, [L, L_C], &base, &lines);
    }
    // An unnamed statement moves into a function.
    let base = format!("{Z}\n[1].map((s: S) => {{\nswitch (s['kind']) {{\n{OLD}\n{SATISFIES}\n}}\n}});\n");
    not_new("unnamed statement", [S, S_C], &base, &new);
}

/// Code that stays, whatever it checks, doesn't hide a new function.
#[test]
fn beside_old_code() {
    let g = format!("\nfunction g(s: S) {{\nswitch (s.kind) {{\n{OLD}\ndefault: return 0;\n}}\n}}\n");
    let base = format!("{Z}{g}");
    let new = user("s: S", "s.kind", OLD, SATISFIES).replace(Z, &base);
    let line = new.lines().position(|l| l == SATISFIES).unwrap() + 1;
    let want = format!("{FOUND} (line {line})");
    let three = files([S, S_C], N, [&base, &base, &new]);
    assert_found("beside", &three, "b.ts", "S", &want);
}

/// An old function that checked nothing gets the switch.
#[test]
fn added_to_an_old_function() {
    let old = |parameter: &str, body: &str| {
        format!("{Z}\nexport function f({parameter}): number {{\n{body}\n}}\n")
    };
    let added = |ty: [&str; 2], base: &str, new: &str| {
        let line = new.lines().position(|l| l.starts_with("default:")).unwrap() + 1;
        let want = format!("{FOUND} (line {line})");
        assert_found(base, &files(ty, N, [base, base, new]), "b.ts", "S", &want);
    };
    let variable = "default: const x: never = s; return x;";
    for default in [variable, SATISFIES, CALL] {
        for (ty, subject) in [([L, L_C], "s"), ([S, S_C], "s.kind")] {
            let switch = format!("switch ({subject}) {{\n{OLD}\n{default}\n}}");
            let new = old("s: S", &switch);
            added(ty, &old("s: S", "return 0;"), &new);
            added(ty, &old("s: S", "// never a switch on s\nreturn 0;"), &new);
            added(ty, &old("", "return 0;"), &new);
            let one_line = format!("{Z}\nexport function f(s: S): number {{ return 0; }}\n");
            added(ty, &one_line, &new);
            // What stays may use the parameter.
            let after = old("s: S", &format!("{switch}\nreturn g(s);"));
            added(ty, &old("s: S", "return g(s);"), &after);
        }
    }
    let new = old("s: S", &format!("switch (s) {{\n{OLD}\n{variable}\n}}"));
    added([L, L_C], &old("s: S", "return s.length;"), &new);

    // An unnamed statement.
    let call = |body: &str| format!("{Z}\n[1].map((s: S) => {{\n{body}\n}});\n");
    let switch = format!("switch (s) {{\n{OLD}\n{variable}\n}}");
    added([L, L_C], &call("return 0;"), &call(&switch));
    added([L, L_C], Z, &call(&switch));

    // Each may have been broken by the new member.
    let new = old("s: S", &format!("switch (s.kind) {{\n{OLD}\n{SATISFIES}\n}}"));
    #[rustfmt::skip]
    let table = [
        old("s: S", "return T[s.kind];"),
        old("s: S", "return s.n;"),
        old("s: S", "return g(s);"),
        old("s: S", "const t: Record<string, number> = {};\nreturn 0;"),
        old("p: S", "return g(p);"),
        old("{ kind }: S", "return T[kind];"),
    ];
    for base in &table {
        not_new(base, [S, S_C], base, &new);
    }
}

/// Moving a switch out of a function is seen whatever comments say.
#[test]
fn already_broken_taken_out() {
    let new = |kept: &str| {
        let h = user("s: S", "s.kind", OLD, SATISFIES).replace("function f(", "function h(");
        let f = format!("{Z}\nexport function f(s: S) {{\n{kept}\nreturn h(s);\n}}\n");
        h.replace(Z, &f)
    };
    let base = user("s: S", "s['kind']", OLD, SATISFIES);
    #[rustfmt::skip]
    let comments = [
        "// the switch is in h, and it ends in never",
        "/* the switch is in h,\nand it ends in never */",
        "g('it\\'s'); // the switch is in h, and it ends in never",
        "g(/\\//, `//`, 'http://x'); // the switch is in h, and it ends in never",
    ];
    for comment in comments {
        not_new(comment, [S, S_C], &base, &new(comment));
    }
    let record = format!(
        "{Z}\nexport function f(s: S) {{\nconst t: Record<S[\"kind\"], number> = {{ a: 1, b: 2 }};\n\
         return t[s.kind];\n}}\n"
    );
    not_new("Record", [S, S_C], &record, &new(""));

    // A comment that goes is no code that goes.
    let kept = format!("{Z}\nexport function g() {{\n// never a switch\nreturn 0;\n}}\n");
    let without = kept.replace("// never a switch\n", "");
    let b = user("s: S", "s.kind", OLD, SATISFIES).replace(Z, &without);
    let line = b.lines().position(|l| l == SATISFIES).unwrap() + 1;
    let want = format!("{FOUND} (line {line})");
    let three = files([S, S_C], N, [&kept, &kept, &b]);
    assert_found("comment removed", &three, "b.ts", "S", &want);
}

/// The start of a file that uses the type, with what else it imports.
fn head(import: &str) -> String {
    format!("{import}{Z}")
}

/// `function name(s: S)` with `body`.
fn function(name: &str, body: &str) -> String {
    format!("\nexport function {name}(s: S): number {{\n{body}\n}}\n")
}

/// The new function that holds the switch.
fn holder(name: &str) -> String {
    function(name, &format!("switch (s.kind) {{\n{OLD}\n{SATISFIES}\n}}"))
}

/// Bodies of an old `f(s: S)` that fail to compile once `S` has another member,
/// with no `switch`, `never` or `Record`.
const OTHER_CHECKS: [&str; 6] = [
    "const t = { a: 1, b: 2 };\nreturn t[s.kind];",
    "const t: { [K in S[\"kind\"]]: number } = { a: 1, b: 2 };\nreturn t[s.kind];",
    "const k: \"a\" | \"b\" = s.kind;\nreturn g(k);",
    "if (s.kind === \"a\") return 1;\nreturn s.m;",
    "if (s.kind === \"a\") {\nreturn 1;\n} else if (s.kind === \"b\") {\nreturn 2;\n}",
    "return { a: 1, b: 2 }[s.kind];",
];

/// The old function checked by other means, and now calls the new one.
#[test]
fn already_broken_taken_out_other_forms() {
    let (h, z) = (holder("h"), Z);
    for body in OTHER_CHECKS {
        let base = format!("{z}{}", function("f", body));
        let f = function("f", "return h(s);");
        not_new(body, [S, S_C], &base, &format!("{z}{f}{h}"));
        let between = function("g", "return h(s);");
        let through = format!("{z}{}{between}{h}", function("f", "return g(s);"));
        not_new(&format!("{body}, through g"), [S, S_C], &base, &through);

        // In a new file, under each name an import may give it.
        let c = format!("{z}{h}");
        let default = c.replace("export function h", "export default function h");
        let unnamed = c.replace("export function h", "export default function ");
        for (import, call, c) in [
            ("import { h } from './c';\n", "return h(s);", &c),
            ("import { h as k } from './c';\n", "return k(s);", &c),
            ("import * as c from './c';\n", "return c.h(s);", &c),
            ("import k from './c';\n", "return k(s);", &default),
            ("import k from './c';\n", "return k(s);", &unnamed),
            ("import { default as k } from './c';\n", "return k(s);", &unnamed),
        ] {
            let b = format!("{}{}", head(import), function("f", call));
            let [a, n, _] = files([S, S_C], N, [z; 3]);
            let four = [a, n, ("b.ts", [&base, &base, &b]), ("c.ts", ["", "", c])];
            assert_silent(&format!("{body}, {import}"), &four);
        }

        // Under another name for the type.
        let renamed = |text: &str| {
            text.replace("{ S }", "{ S as T }")
                .replace("s: S)", "s: T)")
                .replace("S[", "T[")
        };
        let new = renamed(&format!("{z}{f}{h}"));
        not_new(&format!("{body}, S as T"), [S, S_C], &renamed(&base), &new);
        // Only the old function's file calls it so.
        let import = "import { h } from './c';\n";
        let b = renamed(&format!("{}{f}", head(import)));
        let [a, n, _] = files([S, S_C], N, [z; 3]);
        let old = renamed(&base);
        let four = [a, n, ("b.ts", [&old, &old, &b]), ("c.ts", ["", "", &c])];
        assert_silent(&format!("{body}, S as T in one file"), &four);
        // The old one is gone.
        let new = renamed(&format!("{z}{h}"));
        not_new(&format!("{body}, S as T, removed"), [S, S_C], &renamed(&base), &new);

        // Methods.
        let class = |f: &str, h: &str| format!("{z}\nexport class C {{\nf(s: S): number {{\n{f}\n}}\n{h}}}\n");
        let method = format!("h(s: S): number {{\nswitch (s.kind) {{\n{OLD}\n{SATISFIES}\n}}\n}}\n");
        let new = class("return this.h(s);", &method);
        not_new(&format!("{body}, method"), [S, S_C], &class(body, ""), &new);
    }
    let one_line = |body: &str| format!("{z}\nexport function f(s: S): number {{ {body} }}\n");
    let base = one_line("const t = { a: 1, b: 2 }; return t[s.kind];");
    let new = format!("{}{h}", one_line("return h(s);"));
    not_new("one line", [S, S_C], &base, &new);

    // An unnamed statement.
    let call = |body: &str| format!("{z}\n[1].map((s: S) => {{\n{body}\n}});\n");
    let new = format!("{}{h}", call("return h(s);"));
    not_new("unnamed statement", [S, S_C], &call(OTHER_CHECKS[0]), &new);
}

/// Old code that shows no sign of a check doesn't hide the new function.
#[test]
fn new_function_called_by_old_code() {
    let (h, z) = (holder("h"), Z);
    let old = "const t = q();\nreturn t;";
    let plain = |body: &str| format!("\nexport function f(q: Q): number {{\n{body}\n}}\n");
    for (name, before, after) in [
        ("gains a line", function("f", old), function("f", &format!("h(s);\n{old}"))),
        ("loses a line, no call", function("f", old), function("f", "return q();")),
        ("doesn't name the type", plain(old), plain("return h(q);")),
        ("loses a comment", function("f", &format!("// q\n{old}")), function("f", &format!("h(s);\n{old}"))),
    ] {
        let base = format!("{z}{before}");
        let new = format!("{z}{after}{h}");
        let line = new.lines().position(|l| l == SATISFIES).unwrap() + 1;
        let want = format!("{FOUND} (line {line})");
        let three = files([S, S_C], N, [&base, &base, &new]);
        assert_found(name, &three, "b.ts", "S", &want);
    }
}

#[test]
fn already_broken_or_not_new() {
    let new = user("s: S", "s.kind", OLD, SATISFIES);
    let edited = format!("{new}\nexport const y = 1;\n");
    let lacks_b = new.replace("case 'b': return 2;\n", "");
    let old_g = new.replace("function f(", "function g(");
    let second = format!("{old_g}{}", new.strip_prefix(Z).unwrap());
    for (name, versions) in [
        ("one side did both", [Z, new.as_str(), Z]),
        ("old switch", [&new, &new, &new]),
        ("old switch left broken", [&new, &new, &edited]),
        ("added incomplete", [Z, Z, &lacks_b]),
        ("beside a broken one", [&old_g, &old_g, &second]),
    ] {
        assert_silent(name, &files([S, S_C], N, versions));
    }
    let [_, n, b] = files([S, S_C], N, [Z, Z, &new]);
    assert_silent("no member added", &[("a.ts", [S; 3]), n, b]);
    assert_silent("both add the member", &[("a.ts", [S, S_C, S_C]), n, b]);
    // An old switch on another property is broken before the merge.
    let types = [
        "export type S = { kind: 'a'; t: 1 } | { kind: 'b'; t: 2 };\n",
        "export type S = { kind: 'a'; t: 1 } | { kind: 'b'; t: 2 } | { kind: 'c'; t: 3 };\n",
    ];
    let by_t = user("s: S", "s.t", "case 1: case 2: return 1;", SATISFIES)
        .replace("function f(", "function g(");
    let both = format!("{by_t}{}", new.strip_prefix(Z).unwrap());
    assert_silent("another property", &files(types, N, [&by_t, &by_t, &both]));
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "type S = { kind: } | { kind: 'b' };\nfunction f(s: S) { switch (s.kind) { default: s satisfies never } }\n",
        "type S = { kind: 'a' } | { kind: 'b' };\nfunction f(s: S) { switch (s.) { case 'a': return; default: s satisfies } }\n",
        "type S = { kind: 'a' } | { : 'b' };\nfunction f(s: S) { switch (.kind) { default: satisfies never; } }\n",
        "type S = { kind: 'a' } | { kind: 'b' } | { kind: 'c' };\nfunction f(s: S) { switch (s.kind) { case 'a': return; default: s satisfies never; } }\n",
        "type S = | { kind 'a' ;\nfunction f(s: S) { switch (s.kind { case : return; default: { s satisfies never\n",
        "type É = { é: 'é' } | { 'é': 'ü' };\nfunction é(é: É) { switch (é.é) { case 'é': return; default: return é satisfies never } }\n",
        "type S = { kind: '' } | {};\nfunction f(s: S) { switch (s?.kind) { default: throw s satisfies never; } s. = 1; ++; }\n",
        "type S = {} | {};\n[1].map((s: S) => { switch (s.kind) { default: s satisfies never; } });\n",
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
