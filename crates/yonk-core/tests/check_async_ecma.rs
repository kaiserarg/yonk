//! Bead yonk-z9wn5.19: one side makes a TypeScript or JavaScript function
//! `async`, the other adds a call that uses its result without `await`. Git
//! merges both cleanly and the result compares a promise. Every case checks
//! git's own merged text, with the async side on either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::merge::{merge_files_report, MergeOptions, MergeOutcome};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Keeps the two sides' hunks apart.
const PADS: &str = "
function pad1() {
  one();
  two();
}

function pad2() {
  three();
}
";

const SYNC: &str = "export function f(a: string): string {\n  return hash(a);\n}\n";
const ASYNC: &str =
    "export async function f(a: string): Promise<string> {\n  return await digest(a);\n}\n";
const IMPORT: &str = "import { f } from './k';\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-ecma-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        fs::write(dir.join(name), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(output.status.code(), Some(0), "git conflicts:\n{base}");
    String::from_utf8(output.stdout).unwrap()
}

/// One file: base, the side that makes the function async, the calling side.
struct File {
    path: &'static str,
    base: String,
    making: String,
    calling: String,
}

/// The file with the function: `before` becomes `after` on one side, the other
/// appends `added`.
fn declares(path: &'static str, before: &str, after: &str, added: &str) -> File {
    File {
        path,
        base: format!("{before}{PADS}"),
        making: format!("{after}{PADS}"),
        calling: format!("{before}{PADS}{added}"),
    }
}

/// A file that starts with `head`, to which only the calling side adds `added`.
fn user(path: &'static str, head: &str, added: &str) -> File {
    declares(path, head, head, added)
}

/// `src/k.ts` with the function of [`SYNC`] made async.
fn home() -> File {
    declares("src/k.ts", SYNC, ASYNC, "")
}

/// A function that calls `f` and then runs `rest`.
fn caller(rest: &str) -> String {
    format!("\nasync function caller(x: string) {{\n  const h = f(x);\n  {rest}\n}}\n")
}

impl File {
    /// ours, theirs and git's merge, with `side` the one that makes it async.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.making, &self.calling),
            MergeSide::Theirs => (&self.calling, &self.making),
        };
        (ours, theirs, git_merge(&self.base, ours, theirs))
    }
}

fn check_files(files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides: Vec<_> = files.iter().map(|f| f.sides(side)).collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&sides)
        .map(|(f, (ours, theirs, merged))| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

/// Exactly one finding, for `name` in the file at `path`, in both orders.
fn assert_broken(what: &str, files: &[File], path: &str, name: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, name, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        assert!(f.message.contains("without `await`"), "{}", f.message);
    }
}

/// No finding in either order, and not because a file can't be read.
fn assert_silent(what: &str, files: &[File]) {
    for f in files {
        let lang = Language::from_path(Path::new(f.path)).unwrap();
        for text in [&f.base, &f.making, &f.calling] {
            assert!(parse_entities(lang, text).is_ok(), "{what}:\n{text}");
        }
    }
    for side in SIDES {
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// The break next.js repaired in 2293d650f544, trimmed: a new end-to-end test
/// puts the hash into a URL, and the hash function became async.
#[test]
fn the_real_shape_is_reported_once() {
    const HOME: &str = "packages/next/src/shared/lib/router/utils/cache-busting-search-param.ts";
    const TEST: &str = "test/e2e/app-dir/cache-components/cache-components.test.ts";
    let params = "(
  prefetchHeader: '1' | '2' | '0' | undefined,
  segmentPrefetchHeader: string | string[] | undefined,
  stateTreeHeader: string | string[] | undefined,
  nextUrlHeader: string | string[] | undefined
)";
    let files = [
        declares(
            HOME,
            &format!(
                "import {{ hexHash }} from '../../hash'\n\n\
                 export function computeCacheBustingSearchParam{params}: string {{\n  \
                 return hexHash([prefetchHeader || '0', stateTreeHeader || '0'].join(','))\n}}\n"
            ),
            &format!(
                "export async function computeCacheBustingSearchParam{params}: Promise<string> {{\n  \
                 return sha256([prefetchHeader || '0', stateTreeHeader || '0'].join(','))\n}}\n"
            ),
            "",
        ),
        user(
            TEST,
            "import { computeCacheBustingSearchParam } from \
             'next/dist/shared/lib/router/utils/cache-busting-search-param'\n",
            "
describe('cache-components', () => {
  it('should serve the static shell', async () => {
    const requestUrl = new URL('/cases/static', `http://localhost:${port}`)
    const cacheBustingParam = computeCacheBustingSearchParam(
      undefined,
      undefined,
      stateTree,
      undefined
    )
    if (cacheBustingParam) {
      requestUrl.searchParams.set('_rsc', cacheBustingParam)
    }
    const res = await fetchViaHTTP(
      port,
      requestUrl.pathname + requestUrl.search,
      undefined,
      {}
    )
    expect(res.status).toBe(200)
  })
})
",
        ),
    ];
    assert_broken("next.js", &files, TEST, "computeCacheBustingSearchParam");
}

/// The function next.js made async, called in the package that declares it.
#[test]
fn a_call_through_a_long_relative_import_is_reported() {
    const HOME: &str = "packages/next/src/shared/lib/router/utils/cache-busting-search-param.ts";
    const SERVER: &str = "packages/next/src/server/base-server.ts";
    let params = "(\n  prefetch: '1' | '2' | undefined,\n  tree: string | string[] | undefined\n)";
    let files = [
        declares(
            HOME,
            &format!(
                "import {{ hexHash }} from '../../hash'\n\n\
                 export function computeCacheBustingSearchParam{params}: string {{\n  \
                 return hexHash([prefetch || '0', tree || '0'].join(','))\n}}\n"
            ),
            &format!(
                "export async function computeCacheBustingSearchParam{params}: Promise<string> {{\n  \
                 const data = new TextEncoder().encode([prefetch || '0', tree || '0'].join(','))\n  \
                 return toHex(await crypto.subtle.digest('SHA-256', data))\n}}\n"
            ),
            "",
        ),
        user(
            SERVER,
            "import { computeCacheBustingSearchParam } from \
             '../shared/lib/router/utils/cache-busting-search-param'\n",
            "
export async function validate(req: Request, res: Response) {
  const expected = computeCacheBustingSearchParam(
    req.headers['next-router-prefetch'],
    req.headers['next-router-state-tree']
  )
  const actual = new URL(req.url).searchParams.get('_rsc')
  if (expected !== actual) {
    res.statusCode = 400
    return null
  }
}
",
        ),
    ];
    assert_broken("long relative import", &files, SERVER, "computeCacheBustingSearchParam");
}

/// A function without a return type, so only a use that rules a promise out
/// counts, and a file that imports it and adds `added`.
fn url_files(added: &str) -> [File; 2] {
    let before = SYNC.replace(": string {", " {");
    let after = ASYNC.replace(": Promise<string> {", " {");
    [
        declares("src/k.ts", &before, &after, ""),
        user("src/u.ts", IMPORT, added),
    ]
}

#[test]
fn a_result_put_into_a_url_is_reported() {
    for rest in [
        "const r = new URL(x);\n  r.searchParams.set('a', h);",
        "const r = new URL(x);\n  r.searchParams.append('a', h);",
        "const r = new URL(x);\n  if (h) {\n    r.searchParams.set('a', (h));\n  }",
        "const r = new URL(x);\n  r.searchParams.set('a', h);\n  one(r, `${r}`, r.href);",
        "const r = new URL(x);\n  r.searchParams.set('a', h);\n  one(URL.canParse(x));",
    ] {
        assert_broken(rest, &url_files(&caller(rest)), "src/u.ts", "f");
    }
    // `r` is declared further out.
    for declaration in ["const r", "export const r"] {
        let added = format!(
            "\n{declaration} = new URL('http://a');\n{}",
            caller("r.searchParams.set('a', h);")
        );
        assert_broken(&added, &url_files(&added), "src/u.ts", "f");
    }
}

#[test]
fn a_result_put_into_what_may_not_be_a_url_is_silent() {
    let set = "r.searchParams.set('a', h);";
    let on_url = |rest: &str| caller(&format!("const r = new URL(x);\n  {rest}"));
    let mut cases = vec![
        caller(set),
        caller(set).replace("(x: string)", "(x: string, r: URL)"),
        caller(&format!("let r = new URL(x);\n  {set}")),
        caller(&format!("var r = new URL(x);\n  {set}")),
        caller(&format!("const r = new Other(x);\n  {set}")),
        caller(&format!("const r = new o.URL(x);\n  {set}")),
        caller(&format!("const r = URL(x);\n  {set}")),
        caller(&format!("const {{ r }} = new URL(x);\n  {set}")),
        // The nearest `r` is another one.
        format!(
            "\nconst r = new URL('http://a');\n{}",
            caller(&format!("const r = new Other(x);\n  {set}"))
        ),
        format!(
            "\nconst r = new URL('http://a');\n{}",
            caller(set).replace("(x: string)", "(x: string, r: Other)")
        ),
        // `URL` is another class.
        format!("\nclass URL {{}}\n{}", on_url(set)),
        format!("\nconst URL = Other;\n{}", on_url(set)),
        format!("\nfunction p(URL) {{}}\n{}", on_url(set)),
        format!("{}\nURL = Other;\n", on_url(set)),
    ];
    for rest in [
        "{ const r = new Other(x); r.searchParams.set('a', h); }",
        "{ let r = one(); r.searchParams.set('a', h); }",
        "x.map((r) => r.searchParams.set('a', h));",
        "x.map(r => r.searchParams.set('a', h));",
        "x.map(({ r }) => r.searchParams.set('a', h));",
        "for (const r of x) r.searchParams.set('a', h);",
        "const m = new Map();\n  m.set('a', h);",
        "r.set('a', h);",
        "r.other.set('a', h);",
        "o.r.searchParams.set('a', h);",
        "r.searchParams.get('a', h);",
        "r.searchParams['set']('a', h);",
        "r.searchParams?.set('a', h);",
        "r?.searchParams.set('a', h);",
        "r.searchParams.set?.('a', h);",
        "new r.searchParams.set('a', h);",
        "r.searchParams.set(h, 'a');",
        "r.searchParams.set(x, h);",
        "r.searchParams.set('a', h, 1);",
        "r.searchParams.set('a', ...h);",
        "r.searchParams.set('a', [h]);",
        // One good use beside a bad one.
        "r.searchParams.set('a', h);\n  one(await h);",
        "r.searchParams.set('a', h);\n  return h;",
        "r.searchParams.set('a', h);\n  return Promise.all([h]);",
        "r.searchParams.set('a', await h);",
    ] {
        cases.push(on_url(rest));
    }
    for added in &cases {
        // A plain return type must not make up for the doubt.
        assert_silent(added, &[home(), user("src/u.ts", IMPORT, added)]);
        assert_silent(added, &url_files(added));
    }
    let import = format!("{IMPORT}import {{ URL }} from './url';\n");
    assert_silent(
        "imported URL",
        &[home(), user("src/u.ts", &import, &on_url(set))],
    );
}

#[test]
fn an_import_of_the_built_package_is_followed() {
    let bad = caller("one(h.length);");
    let files = |home, source: &str| {
        let import = format!("import {{ f }} from '{source}';\n");
        [
            declares(home, SYNC, ASYNC, ""),
            user("test/u.ts", &import, &bad),
        ]
    };
    for (home, source) in [
        ("packages/pkg/src/a/k.ts", "pkg/dist/a/k"),
        ("packages/pkg/src/a/k.ts", "pkg/dist/a/k.js"),
        ("packages/pkg/src/a/index.ts", "pkg/dist/a"),
        ("packages/pkg/src/a/index.ts", "pkg/dist/a/index.js"),
    ] {
        assert_broken(source, &files(home, source), "test/u.ts", "f");
    }
    for (home, source) in [
        ("packages/pkg/src/a/k.ts", "other/dist/a/k"),
        ("packages/pkg/src/a/k.ts", "pk/dist/a/k"),
        ("packages/pkg/src/a/k.ts", "pkg/a/k"),
        ("packages/pkg/src/a/k.ts", "pkg/lib/a/k"),
        ("packages/pkg/src/a/k.ts", "pkg/dist/k"),
        ("packages/pkg/src/a/k.ts", "@s/pkg/dist/a/k"),
        ("packages/@s/pkg/src/a/k.ts", "@s/pkg/dist/a/k"),
        ("packages/pkg/src/a/k.ts", "pkg/dist/../a/k"),
        ("packages/pkg/src/a/k.ts", "pkg/dist//a/k"),
        ("packages/pkg/src/a/k.ts", "/dist/a/k"),
        ("packages/pkg/src/a/index.ts", "pkg/dist/a.js"),
        ("packages/pkg/src/a/index.ts", "pkg/dist/a/"),
        ("x/packages/pkg/src/a/k.ts", "pkg/dist/a/k"),
        ("packages/pkg/lib/a/k.ts", "pkg/dist/a/k"),
    ] {
        assert_silent(&format!("{home} {source}"), &files(home, source));
    }
    let [home, user_file] = files("packages/pkg/src/a/k.ts", "pkg/dist/a/k");
    let index = user("packages/pkg/src/a/k/index.ts", SYNC, "\ntwo();\n");
    assert_silent("two homes", &[home, index, user_file]);
}

#[test]
fn a_call_in_the_declaring_file_is_reported() {
    let f = declares("x.ts", SYNC, ASYNC, &caller("if (h !== x) one();"));
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let found = check(Language::TypeScript, &f.base, ours, theirs, &merged);
        assert_eq!(found.len(), 1, "{found:?}");
        let (async_side, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(
            found[0].message,
            format!(
                "`f` was made async by {async_side}, but {other} added 1 call that uses its \
                 result without `await`"
            )
        );
    }
    let two = caller("if (h !== x) one();") + &caller("one(h.length);").replace("caller", "other");
    let found = check_files(&[declares("x.ts", SYNC, ASYNC, &two)], MergeSide::Ours);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].message.contains("2 calls that use their result"),
        "{found:?}"
    );
}

/// `merge` runs the same check on one file: it may ask for a decision, but its
/// clean result is never other than git's.
#[test]
fn the_merge_driver_never_edits_the_call() {
    let f = declares("x.ts", SYNC, ASYNC, &caller("if (h !== x) one();"));
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let report = merge_files_report(
            Path::new("x.ts"),
            &f.base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        match report.outcome {
            MergeOutcome::Clean(text) => assert_eq!(text, merged),
            other => panic!("{side:?}: {other:?}"),
        }
    }
}

#[test]
fn every_use_that_needs_the_value_is_reported() {
    for rest in [
        "if (h !== x) one();",
        "if (x == h) one();",
        "if (h) one();",
        "while (!h) one();",
        "one(h ? 1 : 2);",
        "one(h.length);",
        "one((h)!.length as number);",
        "return h.trim();",
        "one(h[0]);",
        "one(h['length']);",
        "return h + 1;",
        "return `${h}!`;",
        "if (h === 'a') one();",
        "return () => h.length;",
        "if (h === x) one(h.length);",
    ] {
        let files = [home(), user("src/u.ts", IMPORT, &caller(rest))];
        assert_broken(rest, &files, "src/u.ts", "f");
    }
    for added in [
        "\nconst h = f('a');\nif (h === 'b') one();\n",
        "\nlet h: string = (f('a'));\none(h.length);\n",
        "\nswitch (one()) {\n  case 1:\n    const h = f('a');\n    two(h.length);\n}\n",
        "\nfor (let i = 0, h = f('a'); i < h.length; i++) one();\n",
        // The argument list is no use of the result, and `f` may be read.
        "\nconst h = f(f.name);\none(h.length, f, [f], { f });\n",
    ] {
        let files = [home(), user("src/u.ts", IMPORT, added)];
        assert_broken(added, &files, "src/u.ts", "f");
    }
}

#[test]
fn a_use_that_may_be_of_a_promise_is_silent() {
    for rest in [
        "one(await h);",
        "const v = await h;\n  one(v.length);",
        "return h;",
        "return Promise.all([h]);",
        "return [h];",
        "one(h);",
        "h.then(one);",
        "h.catch(one);",
        "h['finally'](one);",
        "return { h };",
        "return { a: h };",
        "const g = h;\n  one(g.length);",
        "let g;\n  g = h;",
        "one(typeof h);",
        "one(h instanceof Promise);",
        "one('then' in h);",
        "one(...h);",
        "one(tag`${h}`);",
        "one(h as unknown);",
        "one(h && 1);",
        "one(x[h]);",
        "for (const c of h) one(c);",
        "for await (const c of h) one(c);",
        "const { length } = h;",
        "h.a = 1;",
        "(h.a as number) = 1;",
        "h.a++;",
        "delete h.a;",
        "[h.a] = [1];",
        "two();",
        // One good use beside a bad one, before or after it, or in a closure.
        "if (h !== x) one();\n  one(await h);",
        "one(h);\n  one(h.length);",
        "one(h.length);\n  return () => h;",
        // Another `h`.
        "one(h.length);\n  { const h = 'a'; one(h.length); }",
        "one(h.length);\n  { class h {} }",
        "one(h.length);\n  return (h: string) => h.length;",
    ] {
        let files = [home(), user("src/u.ts", IMPORT, &caller(rest))];
        assert_silent(rest, &files);
        let same_file = declares("x.ts", SYNC, ASYNC, &caller(rest));
        assert_silent(rest, &[same_file]);
    }
}

#[test]
fn a_call_that_is_not_the_whole_value_of_a_local_variable_is_silent() {
    for added in [
        "\nasync function c() {\n  const h = await f('a');\n  one(h.length);\n}\n",
        "\nconst h = f?.('a');\none(h.length);\n",
        "\nconst h = f('a') as any;\none(h.length);\n",
        "\nconst h: string | Promise<string> = f('a');\none(h.length);\n",
        "\nconst { length } = f('a');\none(length);\n",
        "\nconst h = [f('a')];\none(h.length);\n",
        "\nconst h = g(f('a'));\none(h.length);\n",
        "\nconst h = new f('a');\none(h.length);\n",
        "\nconst h = o.f('a');\none(h.length);\n",
        "\nvar h = f('a');\none(h.length);\n",
        "\nexport const h = f('a');\none(h.length);\n",
        "\nconst h = f('a');\none(h.length);\nexport { h };\n",
        "\nf('a');\n",
    ] {
        let files = [home(), user("src/u.ts", IMPORT, added)];
        assert_silent(added, &files);
    }
    let jsx = "\nfunction C() {\n  const h = f('a');\n  return <p title={h.length}>{h}</p>;\n}\n";
    assert_silent("jsx", &[home(), user("src/u.tsx", IMPORT, jsx)]);
}

#[test]
fn every_way_to_import_the_function_is_followed() {
    let bad = caller("one(h.length);");
    let aliased = bad.replace("f(x)", "g(x)");
    for (path, importer, import, added) in [
        (
            "src/k.ts",
            "src/u.ts",
            "import { f as g } from './k';",
            &aliased,
        ),
        ("src/k.ts", "src/u.ts", "import { f } from './k.js';", &bad),
        ("src/k.ts", "src/u.ts", "import d, { f } from './k';", &bad),
        ("dir/index.ts", "u.ts", "import { f } from './dir';", &bad),
        ("k.ts", "a/b/u.tsx", "import { f } from '../../k';", &bad),
        ("k.tsx", "u.ts", "import { f } from './k';", &bad),
    ] {
        let files = [
            declares(path, SYNC, ASYNC, ""),
            user(importer, &format!("{import}\n"), added),
        ];
        assert_broken(import, &files, importer, "f");
    }
    // Exported by a clause instead of on the declaration.
    let clause = |text: &str| format!("export {{ f }};\n{}", text.replace("export ", ""));
    let files = [
        declares("src/k.ts", &clause(SYNC), &clause(ASYNC), ""),
        user("src/u.ts", IMPORT, &bad),
    ];
    assert_broken("export clause", &files, "src/u.ts", "f");
    // A file only the calling side has.
    let files = [
        home(),
        File {
            path: "src/u.ts",
            base: String::new(),
            making: String::new(),
            calling: format!("{IMPORT}{bad}"),
        },
    ];
    assert_broken("new file", &files, "src/u.ts", "f");
}

#[test]
fn every_kind_of_function_is_read() {
    for (path, before, after) in [
        (
            "x.ts",
            "const f = (a: string): string => hash(a);\n",
            "const f = async (a: string): Promise<string> => digest(a);\n",
        ),
        (
            "x.ts",
            "const f = function (a: string): string {\n  return hash(a);\n};\n",
            "const f = async function (a: string): Promise<string> {\n  return digest(a);\n};\n",
        ),
        (
            "x.ts",
            "export default function f(a: string): Hash {\n  return hash(a);\n}\n",
            "export default async function f(a: string): Promise<Hash> {\n  return digest(a);\n}\n",
        ),
    ] {
        let file = declares(path, before, after, &caller("if (h !== x) one();"));
        assert_broken(before, &[file], path, "f");
    }
    // Not annotated: the use has to rule a promise out itself.
    let (before, after) = (
        "export const f = (a) => hash(a);\n",
        "export const f = async (a) => digest(a);\n",
    );
    for rest in ["one(h.length);", "return h + 1;", "return `${h}`;"] {
        let added = caller(rest).replace(": string", "");
        for path in ["x.js", "x.jsx", "x.ts", "x.tsx"] {
            let file = declares(path, before, after, &added);
            assert_broken(rest, &[file], path, "f");
        }
    }
}

#[test]
fn a_function_that_may_have_returned_a_promise_is_silent() {
    let weak = caller("if (h) one();");
    let strong = caller("one(h.length);");
    for (what, before, after, added) in [
        (
            "annotated",
            "function f(a): Promise<string> {\n  return digest(a);\n}\n",
            "async function f(a): Promise<string> {\n  return await digest(a);\n}\n",
            &strong,
        ),
        (
            "union",
            "function f(a): string | PromiseLike<string> {\n  return digest(a);\n}\n",
            "async function f(a): Promise<string> {\n  return await digest(a);\n}\n",
            &strong,
        ),
        (
            "body",
            "function f(a) {\n  return Promise.resolve(a);\n}\n",
            "async function f(a) {\n  return a;\n}\n",
            &strong,
        ),
        (
            "dynamic import",
            "function f(a) {\n  return import('./a');\n}\n",
            "async function f(a) {\n  return await import('./a');\n}\n",
            &strong,
        ),
        (
            "unannotated, weak use",
            "function f(a) {\n  return digest(a);\n}\n",
            "async function f(a) {\n  return await digest(a);\n}\n",
            &weak,
        ),
        (
            "any",
            "function f(a): any {\n  return digest(a);\n}\n",
            "async function f(a): Promise<any> {\n  return await digest(a);\n}\n",
            &weak,
        ),
        (
            "generic",
            "function f<T>(a: T): T {\n  return a;\n}\n",
            "async function f<T>(a: T): Promise<T> {\n  return a;\n}\n",
            &weak,
        ),
        (
            "an alias that is not what the promise wraps",
            "function f(a): Hash {\n  return digest(a);\n}\n",
            "async function f(a): Promise<string> {\n  return await digest(a);\n}\n",
            &weak,
        ),
    ] {
        assert_silent(what, &[declares("x.ts", before, after, added)]);
    }
}

#[test]
fn a_name_that_may_mean_something_else_is_silent() {
    let bad = caller("one(h.length);");
    // Another binding of the name anywhere in the calling file.
    for extra in [
        "function p(f) {\n  return f;\n}\n",
        "const p = f => 1;\n",
        "const p = ({ f }) => 1;\n",
        "const p = ({ a: f }) => 1;\n",
        "const p = ([f]) => 1;\n",
        "function p() {\n  const f = 1;\n}\n",
        "function p() {\n  function f() {}\n}\n",
        "function p() {\n  class f {}\n}\n",
        "for (const f of []) one();\n",
        "try {\n  one();\n} catch (f) {}\n",
        "const p = function f() {};\n",
        "enum f { A }\n",
        "f = one;\n",
    ] {
        let files = [home(), user("src/u.ts", IMPORT, &format!("{bad}\n{extra}"))];
        assert_silent(extra, &files);
        let same_file = declares("x.ts", SYNC, ASYNC, &format!("{bad}\n{extra}"));
        assert_silent(extra, &[same_file]);
    }
    // Another function than the one made async.
    for head in [
        "",
        "import { f } from 'k';\n",
        "import { f } from '@/k';\n",
        "import { f } from './other';\n",
        "import { f } from '../k';\n",
        "import { g as f } from './k';\n",
        "import f from './k';\n",
        "import * as f from './k';\n",
        "const { f } = require('./k');\n",
        "import { f } from './k';\nvi.mock('./k');\n",
        "import { f } from './k';\njest.doMock('./k', () => ({}));\n",
    ] {
        assert_silent(head, &[home(), user("src/u.ts", head, &bad)]);
    }
    let namespace = caller("one(h.length);").replace("f(x)", "k.f(x)");
    let files = [
        home(),
        user("src/u.ts", "import * as k from './k';\n", &namespace),
    ];
    assert_silent("namespace", &files);
    // Two files `./k` may name.
    let files = [
        home(),
        user("src/k/index.ts", SYNC, "\ntwo();\n"),
        user("src/u.ts", IMPORT, &bad),
    ];
    assert_silent("two homes", &files);
    // The module doesn't export it, or only as something else.
    for (before, after) in [
        (SYNC.replace("export ", ""), ASYNC.replace("export ", "")),
        (
            SYNC.replace("export ", "export default "),
            ASYNC.replace("export ", "export default "),
        ),
    ] {
        let files = [
            declares("src/k.ts", &before, &after, ""),
            user("src/u.ts", IMPORT, &bad),
        ];
        assert_silent(&before, &files);
    }
}

#[test]
fn a_function_whose_kind_is_not_certain_is_silent() {
    let bad = caller("one(h.length);");
    for (what, before, after) in [
        (
            "overloads",
            "function f(a: number): number;\nfunction f(a: string): string;\n\
             function f(a: any): any {\n  return a;\n}\n",
            "function f(a: number): number;\nfunction f(a: string): Promise<string>;\n\
             async function f(a: any): Promise<any> {\n  return a;\n}\n",
        ),
        (
            "generator",
            "function* f(a) {\n  yield a;\n}\n",
            "async function* f(a) {\n  yield a;\n}\n",
        ),
        (
            "annotated constant",
            "const f: Hasher = (a) => hash(a);\n",
            "const f: Hasher = async (a) => digest(a);\n",
        ),
        (
            "wrapped",
            "const f = sync((a) => hash(a));\n",
            "const f = sync(async (a) => digest(a));\n",
        ),
        (
            "async only inside",
            "function f(a) {\n  return hash(a);\n}\n",
            "function f(a) {\n  run(async () => a);\n  return hash(a);\n}\n",
        ),
        (
            "async only in a comment",
            "function f(a) {\n  return hash(a);\n}\n",
            "/* async */ function f(/* async */ a) {\n  return hash(a);\n}\n",
        ),
        (
            "method",
            "class A {\n  f(a) {\n    return hash(a);\n  }\n}\n",
            "class A {\n  async f(a) {\n    return digest(a);\n  }\n}\n",
        ),
        (
            "async in base",
            "async function f(a) {\n  return hash(a);\n}\n",
            "async function f(a) {\n  return digest(a);\n}\n",
        ),
        (
            "made sync",
            "async function f(a) {\n  return hash(a);\n}\n",
            "function f(a) {\n  return hash(a);\n}\n// async\n",
        ),
    ] {
        assert_silent(what, &[declares("x.ts", before, after, &bad)]);
    }
}

#[test]
fn a_problem_the_merge_did_not_cause_is_silent() {
    let bad = caller("one(h.length);");
    let kept = format!("{IMPORT}{bad}");
    // The call was there before.
    assert_silent(
        "in base",
        &[home(), user("src/u.ts", &kept, "\nthree();\n")],
    );
    // The async side has the same call.
    let both = File {
        path: "src/u.ts",
        base: format!("{IMPORT}{PADS}"),
        making: format!("{IMPORT}{PADS}{bad}"),
        calling: format!("{IMPORT}{PADS}{bad}"),
    };
    assert_silent("on both sides", &[home(), both]);
    // Both sides made it async.
    let both = File {
        path: "x.ts",
        base: format!("{SYNC}{PADS}"),
        making: format!("{ASYNC}{PADS}"),
        calling: format!("{ASYNC}{PADS}{bad}"),
    };
    assert_silent("async on both sides", &[both]);
    // The side that made it async added the call itself.
    let own = File {
        path: "x.ts",
        base: format!("{SYNC}{PADS}"),
        making: format!("{ASYNC}{PADS}{bad}"),
        calling: format!("{SYNC}{}", PADS.replace("two", "four")),
    };
    let found = check_files(&[own], MergeSide::Ours);
    assert!(found.is_empty(), "{found:?}");
    // One call in base that the async side awaits, and a new one.
    let old = "\nasync function old() {\n  const h = f('b');\n  one(h.length);\n}\n";
    let file = File {
        path: "x.ts",
        base: format!("{SYNC}{old}{PADS}"),
        making: format!("{ASYNC}{}{PADS}", old.replace("= f", "= await f")),
        calling: format!("{SYNC}{old}{PADS}{bad}"),
    };
    assert_broken("one new", &[file], "x.ts", "f");
}

#[test]
fn a_file_that_cannot_be_read_is_silent() {
    let bad = caller("one(h.length);");
    let f = declares("x.ts", SYNC, ASYNC, &bad);
    let marks = "<<<<<<< ours\none();\n=======\ntwo();\n>>>>>>> theirs\n";
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let run = |base: &str, ours: &str, theirs: &str, merged: &str| {
            check(Language::TypeScript, base, ours, theirs, merged)
        };
        assert_eq!(run(&f.base, ours, theirs, &merged).len(), 1);
        for found in [
            run(&f.base, ours, theirs, &format!("{merged}{marks}")),
            run(&format!("{} (((", f.base), ours, theirs, &merged),
            run("", ours, theirs, &merged),
            run("", "", "", ""),
        ] {
            assert!(
                found.iter().all(|f| f.kind != FindingKind::ArityMismatch),
                "{found:?}"
            );
        }
    }
    let broken = format!("{bad}\nfunction (((\n");
    for side in SIDES {
        let found = check_files(&[home(), user("src/u.ts", IMPORT, &bad)], side);
        assert_eq!(found.len(), 1, "{found:?}");
        let found = check_files(&[home(), user("src/u.ts", IMPORT, &broken)], side);
        assert!(found.is_empty(), "{found:?}");
    }
}

#[test]
fn names_that_are_not_ascii_are_read() {
    let name = |text: &str| text.replace("f(", "größe(");
    let added = "\nconst höhe = größe('é');\none(`ü${höhe}`);\n";
    let file = declares("x.ts", &name(SYNC), &name(ASYNC), added);
    assert_broken("umlauts", &[file], "x.ts", "größe");
}
