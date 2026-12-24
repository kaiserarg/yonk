//! Check calls without `await` of a function the other side made `async`
//! (`checks/async_ecma.rs`) against a small model: one side makes top-level
//! TypeScript or JavaScript functions async, the other adds calls of them,
//! some of which use the promise as if it were the result.
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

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

/// The names of the two functions, and what an aliased import calls them.
const NAMES: [&str; 2] = ["load", "parse"];
const ALIASES: [&str; 2] = ["fetchRow", "readRow"];

/// A code shape. `$f` is the function called, `$h` the variable that holds
/// the result and `$r` a `const` set to a `new URL(..)`.
struct Shape {
    text: &'static str,
    ts_only: bool,
}

const fn both(text: &'static str) -> Shape {
    Shape {
        text,
        ts_only: false,
    }
}

const fn ts(text: &'static str) -> Shape {
    Shape {
        text,
        ts_only: true,
    }
}

/// The call is the whole value of a `const` or `let`.
const PLAIN_BINDS: &[Shape] = &[
    both("const $h = $f(1);"),
    both("let $h = $f(1);"),
    both("const $h = ($f(1));"),
    both("const one$h = 1, $h = $f(1);"),
    ts("const $h = $f(1)!;"),
    ts("const $h: any = $f(1);"),
];

/// Bindings after which no use of `$h` may be reported. The last four are not
/// valid on a promise, but the module doc puts them out of the check's reach.
const OTHER_BINDS: &[Shape] = &[
    both(AWAITED),
    both("const $h = await ($f(1));"),
    both("let $h = $f(1);\n$h = await $h;"),
    both("const p$h = $f(1);\nconst $h = await p$h;"),
    both("const [$h] = await Promise.all([$f(1)]);"),
    both("const $h = wrap($f(1));"),
    both("const $h = $f;"),
    ts("const $h: Promise<any> = $f(1);"),
    both("var $h = $f(1);"),
    both("const $h = $f?.(1);"),
    both("const $h = $f(1).name;"),
    both("const { name: $h } = $f(1);"),
];
const AWAITED: &str = "const $h = await $f(1);";

/// Uses that make no sense on a promise.
const STRONG_USES: &[Shape] = &[
    both("log($h.name);"),
    both("log($h.rows.length);"),
    both("log($h.format(2));"),
    both("log($h?.name);"),
    both("log(($h).name);"),
    both("log($h['name']);"),
    both("log($h[0]);"),
    both("log($h + 1);"),
    both("log(1 - $h);"),
    both("log($h * 2);"),
    both("log($h / 2);"),
    both("log($h % 2);"),
    both("log($h ** 2);"),
    both("log($h < 3);"),
    both("log(3 > $h);"),
    both("log($h <= 3);"),
    both("log($h >= 3);"),
    both("log($h === 'a');"),
    both("log(3 !== $h);"),
    both("log($h == `a`);"),
    both("log($h != 3);"),
    both("log(`v${$h}`);"),
    both("return $h + 1;"),
    both("$r.searchParams.set('key', $h);"),
    both("$r.searchParams.append('key', $h);"),
    ts("log($h!.name);"),
];

/// Uses that are only wrong when the function is known to have returned a
/// plain value: they make sense on something that may be a promise.
const WEAK_USES: &[Shape] = &[
    both("if ($h) log(1);"),
    both("while ($h) { break; }"),
    both("log($h ? 1 : 2);"),
    both("log(!$h);"),
    both("log($h === other);"),
    both("log(null != $h);"),
];

/// Uses that a promise supports, or that may hand it to code that awaits it.
/// One of them clears the variable, whatever else is done with it.
const PROMISE_USES: &[Shape] = &[
    both("log(await $h);"),
    both("log((await $h).name);"),
    both("return $h;"),
    both("$h.then(log);"),
    both("$h.then((v) => log(v.name));"),
    both("$h.catch(log);"),
    both("$h.finally(log);"),
    both("$h['then'](log);"),
    both("log($h);"),
    both("log([$h]);"),
    both("log({ $h });"),
    both("log({ key: $h });"),
    both("store.last = $h;"),
    both("log(typeof $h);"),
    both("log($h ?? 1);"),
    both("log(() => $h);"),
    both("log($h[key]);"),
    both("$h.name = 1;"),
    both("log(tag`v${$h}`);"),
    both("$r.searchParams.set($h, 'a');"),
    ts("log($h as any);"),
];

/// A second meaning of `$f` in the file, so nothing in it can be judged.
const SHADOWS: &[&str] = &[
    "function shadow($f) {\n  return $f(1);\n}\n",
    "function shadow() {\n  const $f = other;\n  return $f(1);\n}\n",
    "function shadow() {\n  function $f() {}\n  return $f(1);\n}\n",
    "const shadow = ({ $f }) => $f(1);\n",
    "const shadow = $f => $f(1);\n",
    "function shadow() {\n  try {\n    log(1);\n  } catch ($f) {\n    log($f);\n  }\n}\n",
    "function shadow() {\n  class $f {}\n  return new $f();\n}\n",
];

const MOCKS: &[&str] = &[
    "jest.mock('./api');\n",
    "vi.mock('./util', () => ({}));\n",
    "jest.doMock('./api', () => ({}));\n",
    "jest.unstable_mockModule('./api', () => ({}));\n",
];

const SOURCES: &[&str] = &["./api", "./api.js", "../src/api"];

const UTIL: &str = "import { items, key, log, mode, other, ready, store, table, tag, tick, wrap } \
                    from './util';\n";

/// What a function returns, before and after it is made async.
struct Returns {
    label: &'static str,
    ts_only: bool,
    generics: &'static str,
    /// Return type annotations.
    was: &'static str,
    made: &'static str,
    /// Its value.
    value: &'static str,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Certainly a plain value: every use of it is broken.
    Value,
    /// Only a strong use is certainly broken.
    Unknown,
    /// Already a promise: `async` changed nothing for callers.
    Promise,
}

const fn typed(label: &'static str, was: &'static str, made: &'static str, kind: Kind) -> Returns {
    Returns {
        label,
        ts_only: true,
        generics: "",
        was,
        made,
        value: "table[n]",
        kind,
    }
}

const RETURNS: &[Returns] = &[
    Returns {
        ts_only: false,
        ..typed("inferred", "", "", Kind::Unknown)
    },
    Returns {
        ts_only: false,
        value: "Promise.resolve(n)",
        ..typed("inferred promise", "", "", Kind::Promise)
    },
    typed("primitive", ": number", ": Promise<number>", Kind::Value),
    typed("array", ": Row[]", ": Promise<Row[]>", Kind::Value),
    typed("annotation dropped", ": string | 1", "", Kind::Value),
    typed("wrapped", ": Row", ": Promise<Row>", Kind::Value),
    typed("any", ": any", ": Promise<any>", Kind::Unknown),
    Returns {
        generics: "<T>",
        ..typed("generic", ": T", ": Promise<T>", Kind::Unknown)
    },
    typed("promise", ": Promise<Row>", ": Promise<Row>", Kind::Promise),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Changer,
    Other,
    Merged,
}
use Version::*;

/// Which versions of a function are async.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Made {
    ByChanger,
    ByBoth,
    Always,
    Never,
}

impl Made {
    fn is_async(self, version: Version) -> bool {
        match self {
            Made::ByChanger => matches!(version, Changer | Merged),
            Made::ByBoth => version != Base,
            Made::Always => true,
            Made::Never => false,
        }
    }
}

#[derive(Clone, Debug)]
struct Func {
    made: Made,
    returns: usize,
    /// `function f`, `const f = () =>` or `const f = function`.
    form: usize,
    /// `export { f }` instead of an `export` before the declaration.
    export_clause: bool,
    /// The other file imports it under another name.
    aliased: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Use {
    Strong(usize),
    Weak(usize),
    Promise(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Body,
    Block,
    Case,
    Callback,
    ForInit,
    Module,
}

/// Code that calls a function and uses the result.
#[derive(Clone, Debug)]
struct Caller {
    func: usize,
    plain_bind: bool,
    bind: usize,
    uses: Vec<Use>,
    place: Place,
    use_file: bool,
}

/// The shape `i` of those the language has.
fn pick(shapes: &'static [Shape], i: usize, is_ts: bool) -> &'static str {
    let mut fit = shapes.iter().filter(|s| is_ts || !s.ts_only);
    let n = fit.clone().count();
    fit.nth(i % n).expect("i % n < n").text
}

impl Caller {
    fn bind(&self, is_ts: bool) -> &'static str {
        let shapes = if self.plain_bind {
            PLAIN_BINDS
        } else {
            OTHER_BINDS
        };
        pick(shapes, self.bind, is_ts)
    }

    fn uses(&self, is_ts: bool) -> Vec<&'static str> {
        let text = |u: &Use| match *u {
            Use::Strong(i) => pick(STRONG_USES, i, is_ts),
            Use::Weak(i) => pick(WEAK_USES, i, is_ts),
            Use::Promise(i) => pick(PROMISE_USES, i, is_ts),
        };
        self.uses.iter().map(text).collect()
    }

    /// Where it really goes: some shapes don't fit everywhere.
    fn place(&self, is_ts: bool) -> Place {
        match self.place {
            Place::ForInit if self.bind(is_ts).contains('\n') => Place::Block,
            Place::Module if self.uses(is_ts).iter().any(|u| u.starts_with("return")) => {
                Place::Body
            }
            place => place,
        }
    }

    /// `awaited`: the changing side already made this call wait.
    fn render(&self, is_ts: bool, id: &str, callee: &str, awaited: bool) -> String {
        let bind = if awaited { AWAITED } else { self.bind(is_ts) };
        let uses = self.uses(is_ts).join("\n");
        let place = self.place(is_ts);
        let code = match place {
            Place::Body | Place::Module => format!("{bind}\n{uses}"),
            Place::Block => format!("if (ready) {{\n{bind}\n{uses}\n}}"),
            Place::Case => format!("switch (mode) {{\ncase 1:\n{bind}\n{uses}\n}}"),
            Place::Callback => format!("items.forEach(async (item) => {{\n{bind}\n{uses}\n}});"),
            Place::ForInit => format!("for ({bind} ready; ) {{\n{uses}\n}}"),
        };
        // Always a statement of the function or module itself: the check does
        // not find one declared in a `case`.
        let url = if uses.contains("$r") {
            "const $r = new URL('https://example.com');\n"
        } else {
            ""
        };
        let code = if place == Place::Module {
            format!("{url}{code}\n")
        } else {
            format!("export async function run_{id}() {{\n{url}{code}\n}}\n")
        };
        code.replace("$f", callee)
            .replace("$h", &format!("h_{id}"))
            .replace("$r", &format!("r_{id}"))
    }
}

#[derive(Clone, Debug)]
struct Shadow {
    func: usize,
    form: usize,
    use_file: bool,
    /// It hides the function's own name, which an aliased import doesn't use.
    original: bool,
    /// Base has it too, not only the other side.
    in_base: bool,
}

#[derive(Clone, Debug)]
struct Case {
    is_ts: bool,
    changer: MergeSide,
    two_files: bool,
    source: usize,
    funcs: [Func; 2],
    /// Calls the other side adds.
    added: Vec<Caller>,
    /// A call in base, and whether the changing side makes it wait.
    existing: Option<(Caller, bool)>,
    /// A call the changing side adds.
    own: Option<Caller>,
    shadow: Option<Shadow>,
    /// The other file mocks a module; `true`: in base too.
    mock: Option<(usize, bool)>,
}

impl Case {
    fn returns(&self, func: usize) -> &'static Returns {
        let mut fit = RETURNS.iter().filter(|r| self.is_ts || !r.ts_only);
        let n = fit.clone().count();
        fit.nth(self.funcs[func].returns % n).expect("i % n < n")
    }

    fn file(&self, use_file: bool) -> usize {
        usize::from(self.two_files && use_file)
    }

    /// What `func` is called in `file`.
    fn local(&self, func: usize, file: usize) -> &'static str {
        if file == 1 && self.funcs[func].aliased {
            ALIASES[func]
        } else {
            NAMES[func]
        }
    }

    fn shadowed(&self, s: &Shadow) -> &'static str {
        if s.original {
            NAMES[s.func]
        } else {
            self.local(s.func, self.file(s.use_file))
        }
    }

    fn paths(&self) -> [&'static str; 2] {
        if self.is_ts {
            ["src/api.ts", "src/usage.ts"]
        } else {
            ["src/api.js", "src/usage.js"]
        }
    }

    fn render_func(&self, func: usize, version: Version) -> String {
        let (f, r, name) = (&self.funcs[func], self.returns(func), NAMES[func]);
        let is_async = f.made.is_async(version);
        let (is_async, wait, returns) = if is_async {
            ("async ", "  await tick();\n", r.made)
        } else {
            ("", "", r.was)
        };
        let param = if self.is_ts { "n: number" } else { "n" };
        let head = format!("{}({param}){returns}", r.generics);
        let body = format!("{{\n{wait}  return {};\n}}", r.value);
        let code = match f.form {
            0 => format!("{is_async}function {name}{head} {body}\n"),
            1 => format!("const {name} = {is_async}{head} => {body};\n"),
            _ => format!("const {name} = {is_async}function {head} {body};\n"),
        };
        if f.export_clause {
            format!("{code}export {{ {name} }};\n")
        } else {
            format!("export {code}")
        }
    }

    fn render(&self, version: Version, file: usize) -> String {
        let changed = matches!(version, Changer | Merged);
        let extended = matches!(version, Other | Merged);
        let mut parts = vec![UTIL.to_string()];
        if file == 0 {
            if self.is_ts {
                parts.push("export interface Row {\n  name: string;\n}\n".into());
            }
            parts.extend((0..2).map(|f| self.render_func(f, version)));
        } else {
            let names = [0, 1].map(|f| match self.local(f, 1) {
                local if local == NAMES[f] => local.to_string(),
                local => format!("{} as {local}", NAMES[f]),
            });
            let source = SOURCES[self.source];
            parts.push(format!(
                "import {{ {} }} from '{source}';\n",
                names.join(", ")
            ));
            if let Some((form, in_base)) = self.mock {
                if in_base || extended {
                    parts.push(MOCKS[form].into());
                }
            }
        }
        let mut call = |c: &Caller, id: &str, awaited| {
            if self.file(c.use_file) == file {
                parts.push(c.render(self.is_ts, id, self.local(c.func, file), awaited));
            }
        };
        if let Some((c, fixed)) = &self.existing {
            call(c, "old", changed && *fixed);
        }
        if let (Some(c), true) = (&self.own, changed) {
            call(c, "own", false);
        }
        if extended {
            for (i, c) in self.added.iter().enumerate() {
                call(c, &format!("new{i}"), false);
            }
        }
        if let Some(s) = &self.shadow {
            if self.file(s.use_file) == file && (s.in_base || extended) {
                parts.push(SHADOWS[s.form].replace("$f", self.shadowed(s)));
            }
        }
        parts.join("\n")
    }

    /// Each file's path and its four versions, in the order given.
    fn files(&self, versions: [Version; 4]) -> Vec<(&'static str, [String; 4])> {
        (0..=usize::from(self.two_files))
            .map(|i| (self.paths()[i], versions.map(|v| self.render(v, i))))
            .collect()
    }

    fn merge(&self) -> Vec<(&'static str, [String; 4])> {
        self.files(match self.changer {
            MergeSide::Ours => [Base, Changer, Other, Merged],
            MergeSide::Theirs => [Base, Other, Changer, Merged],
        })
    }

    /// The model: why a call that the other side adds must not be reported.
    /// Without a reason it is broken.
    fn reasons(&self, c: &Caller) -> Vec<&'static str> {
        let file = self.file(c.use_file);
        let mut out = Vec::new();
        match self.funcs[c.func].made {
            Made::ByChanger => {}
            Made::ByBoth => out.push("made async by both"),
            Made::Always => out.push("async in base"),
            Made::Never => out.push("not async"),
        }
        let returns = self.returns(c.func);
        if returns.kind == Kind::Promise {
            out.push(returns.label);
        }
        if !c.plain_bind {
            out.push(c.bind(self.is_ts));
        }
        let texts = c.uses(self.is_ts);
        let promise = c.uses.iter().zip(texts);
        out.extend(
            promise
                .filter(|(u, _)| matches!(u, Use::Promise(_)))
                .map(|(_, text)| text),
        );
        let strong = c.uses.iter().any(|u| matches!(u, Use::Strong(_)));
        let weak = c.uses.iter().any(|u| matches!(u, Use::Weak(_)));
        if weak && !strong && returns.kind == Kind::Unknown {
            out.push("weak use of an unknown type");
        }
        if let Some(s) = &self.shadow {
            if self.file(s.use_file) == file && self.shadowed(s) == self.local(c.func, file) {
                out.push(SHADOWS[s.form]);
            }
        }
        if let (Some((form, _)), 1) = (self.mock, file) {
            out.push(MOCKS[form]);
        }
        out
    }

    /// How many added calls of each function are broken, by file path and
    /// function name.
    fn broken(&self) -> BTreeMap<(&'static str, &'static str), usize> {
        let mut out = BTreeMap::new();
        for c in self.added.iter().filter(|c| self.reasons(c).is_empty()) {
            let path = self.paths()[self.file(c.use_file)];
            *out.entry((path, NAMES[c.func])).or_default() += 1;
        }
        out
    }

    /// Nothing is broken, but one detail of an added call decides that.
    fn is_near_miss(&self) -> bool {
        self.broken().is_empty() && self.added.iter().any(|c| self.reasons(c).len() == 1)
    }
}

fn funcs() -> impl Strategy<Value = Func> {
    (
        prop_oneof![
            12 => Just(Made::ByChanger),
            1 => Just(Made::ByBoth),
            1 => Just(Made::Always),
            1 => Just(Made::Never),
        ],
        0..RETURNS.len() * 2, // A multiple of both languages' counts.
        0usize..3,
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(made, returns, form, export_clause, aliased)| Func {
            made,
            returns,
            form,
            export_clause,
            aliased,
        })
}

fn callers() -> impl Strategy<Value = Caller> {
    let plain_use = prop_oneof![
        2 => any::<usize>().prop_map(Use::Strong),
        1 => any::<usize>().prop_map(Use::Weak),
    ];
    (
        0usize..2,
        prop::bool::weighted(0.75),
        any::<usize>(),
        prop::collection::vec(plain_use, 1..4),
        prop::option::weighted(0.3, (any::<usize>(), any::<usize>())),
        prop::sample::select(vec![
            Place::Body,
            Place::Block,
            Place::Case,
            Place::Callback,
            Place::ForInit,
            Place::Module,
        ]),
        any::<bool>(),
    )
        .prop_map(
            |(func, plain_bind, bind, mut uses, promise_use, place, use_file)| {
                if let Some((at, i)) = promise_use {
                    uses.insert(at % (uses.len() + 1), Use::Promise(i));
                }
                Caller {
                    func,
                    plain_bind,
                    bind,
                    uses,
                    place,
                    use_file,
                }
            },
        )
}

fn shadows() -> impl Strategy<Value = Shadow> {
    (
        0usize..2,
        0..SHADOWS.len(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(func, form, use_file, original, in_base)| Shadow {
            func,
            form,
            use_file,
            original,
            in_base,
        })
}

fn cases() -> impl Strategy<Value = Case> {
    (
        prop::bool::weighted(0.6),
        any::<bool>(),
        any::<bool>(),
        0..SOURCES.len(),
        [funcs(), funcs()],
        prop::collection::vec(callers(), 1..4),
        prop::option::weighted(0.3, (callers(), any::<bool>())),
        prop::option::weighted(0.3, callers()),
        prop::option::weighted(0.2, shadows()),
        prop::option::weighted(0.25, (0..MOCKS.len(), any::<bool>())),
    )
        .prop_map(
            |(is_ts, ours, two_files, source, funcs, added, existing, own, shadow, mock)| Case {
                is_ts,
                changer: if ours {
                    MergeSide::Ours
                } else {
                    MergeSide::Theirs
                },
                two_files,
                source,
                funcs,
                added,
                existing,
                own,
                shadow,
                mock: mock.filter(|_| two_files),
            },
        )
}

fn language(path: &str) -> Language {
    if path.ends_with(".ts") {
        Language::TypeScript
    } else {
        Language::JavaScript
    }
}

/// This check's findings, sorted, each with its file's path.
fn missing_awaits(files: &[(&'static str, [String; 4])]) -> Vec<Finding> {
    let mut found = match files {
        [(path, [base, ours, theirs, merged])] => {
            let mut found = check(language(path), base, ours, theirs, merged);
            for f in &mut found {
                f.path = Some(path.to_string());
            }
            found
        }
        _ => {
            let versions: Vec<FileVersions> = files
                .iter()
                .map(|(path, [base, ours, theirs, merged])| FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                })
                .collect();
            check_merge(&versions)
        }
    };
    found.retain(|f| {
        f.kind == FindingKind::ArityMismatch && f.message.contains("was made async by")
    });
    found.sort();
    found
}

/// `found` as the same merge reports it with ours and theirs swapped.
fn swapped(mut found: Vec<Finding>) -> Vec<Finding> {
    for f in &mut found {
        let (side, before, after) = match f.side {
            Some(MergeSide::Ours) => (MergeSide::Theirs, ["ours", "theirs"], ["theirs", "ours"]),
            _ => (MergeSide::Ours, ["theirs", "ours"], ["ours", "theirs"]),
        };
        let words = |[changer, other]: [&str; 2]| format!("async by {changer}, but {other} ");
        f.side = Some(side);
        f.message = f.message.replace(&words(before), &words(after));
    }
    found.sort();
    found
}

fn dump(files: &[(&'static str, [String; 4])]) -> String {
    let mut out = String::new();
    for (path, versions) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            out += &format!("--- {path} {label}\n{text}");
        }
    }
    out
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn misused_promises_are_reported_and_valid_calls_never(c in cases()) {
        let files = c.merge();
        let found = missing_awaits(&files);
        let expected = c.broken();
        let ctx = format!("expected {expected:?}\nfound {found:#?}\n{}", dump(&files));
        // A version that doesn't parse is never judged, which would hide a
        // mistake in the generator.
        for (path, versions) in &files {
            for text in versions {
                let parsed = parse_entities(language(path), text);
                prop_assert!(parsed.is_ok(), "{text}\n{ctx}");
            }
        }
        // One finding per file and function; the message counts the calls.
        prop_assert_eq!(found.len(), expected.len(), "{}", ctx);
        for (f, ((path, name), n)) in found.iter().zip(&expected) {
            let calls = if *n == 1 { "call" } else { "calls" };
            prop_assert!(
                f.path.as_deref() == Some(*path)
                    && f.symbol == *name
                    && f.side == Some(c.changer)
                    && f.message.contains(&format!("`{name}` was made async"))
                    && f.message.contains(&format!("added {n} {calls} ")),
                "{ctx}"
            );
        }

        let mut mirrored = files.clone();
        for (_, versions) in &mut mirrored {
            versions.swap(1, 2);
        }
        prop_assert_eq!(swapped(missing_awaits(&mirrored)), found, "{}", ctx);
    }

    #[test]
    fn one_sided_merges_have_no_finding(c in cases()) {
        for side in [Changer, Other, Merged] {
            for versions in [[Base, side, Base, side], [Base, Base, side, side]] {
                let files = c.files(versions);
                let found = missing_awaits(&files);
                prop_assert!(found.is_empty(), "{found:#?}\n{}", dump(&files));
            }
        }
    }
}

#[test]
fn generator_reaches_the_check() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    const SAMPLES: usize = 2048;
    let (mut reported, mut near_misses) = (0, 0);
    // By language, then by the file the finding is in.
    let mut reported_in = [[0; 2]; 2];
    let mut several = 0;
    // Broken calls next to a call of the changing side, one in base, and a
    // shadow of a name the file doesn't use.
    let mut beside = [0; 4];
    // What broken calls look like, and what alone keeps others valid.
    let mut broken_shapes = BTreeSet::new();
    let mut broken_places = BTreeSet::new();
    let mut only_reasons = BTreeSet::new();
    for _ in 0..SAMPLES {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let files = c.merge();
        let found = missing_awaits(&files);
        // Rare shapes may miss the property's 256 cases, but not this sample.
        assert_eq!(found.len(), c.broken().len(), "{}", dump(&files));
        reported += usize::from(!found.is_empty());
        near_misses += usize::from(found.is_empty() && c.is_near_miss());
        for f in &found {
            let in_use_file = f.path.as_deref() == Some(c.paths()[1]);
            reported_in[usize::from(c.is_ts)][usize::from(in_use_file)] += 1;
        }
        several += usize::from(c.broken().values().any(|n| *n > 1));
        if !found.is_empty() {
            let fixed = c.existing.as_ref().map(|(_, fixed)| *fixed);
            beside[0] += usize::from(c.own.is_some());
            beside[1] += usize::from(fixed == Some(true));
            beside[2] += usize::from(fixed == Some(false));
            beside[3] += usize::from(c.shadow.is_some());
        }
        for caller in &c.added {
            match c.reasons(caller)[..] {
                [] => {
                    let returns = c.returns(caller.func);
                    broken_shapes.insert(returns.label);
                    broken_shapes.insert(caller.bind(c.is_ts));
                    broken_places.insert(caller.place(c.is_ts));
                    // Several uses: which of them counts is not known.
                    if let [text] = caller.uses(c.is_ts)[..] {
                        broken_shapes.insert(text);
                    }
                }
                [reason] => {
                    only_reasons.insert(reason);
                }
                _ => {}
            }
        }
    }
    eprintln!(
        "of {SAMPLES}: reported {reported}, near misses {near_misses}, by language and file \
         {reported_in:?}, several calls {several}, beside {beside:?}"
    );
    assert!(reported * 10 >= SAMPLES);
    assert!(near_misses * 10 >= SAMPLES);
    assert!(reported_in.iter().flatten().all(|n| *n >= 20));
    assert!(several >= 20 && beside.iter().all(|n| *n >= 20));

    let texts = |shapes: &[&'static [Shape]]| -> Vec<&'static str> {
        shapes.iter().flat_map(|s| s.iter()).map(|s| s.text).collect()
    };
    let labels = |promise: bool| {
        RETURNS
            .iter()
            .filter(move |r| (r.kind == Kind::Promise) == promise)
            .map(|r| r.label)
    };
    let mut must_break = texts(&[PLAIN_BINDS, STRONG_USES, WEAK_USES]);
    must_break.extend(labels(false));
    let mut must_excuse = texts(&[OTHER_BINDS, PROMISE_USES]);
    must_excuse.extend(labels(true));
    must_excuse.extend(SHADOWS.iter().chain(MOCKS));
    must_excuse.extend([
        "made async by both",
        "async in base",
        "not async",
        "weak use of an unknown type",
    ]);
    must_break.retain(|s| !broken_shapes.contains(s));
    must_excuse.retain(|s| !only_reasons.contains(s));
    assert!(must_break.is_empty(), "never broken: {must_break:#?}");
    assert!(must_excuse.is_empty(), "never decisive: {must_excuse:#?}");
    assert_eq!(broken_places.len(), 6, "{broken_places:?}");
}
