//! Check argument-count findings against ranges computed from generated
//! parameter lists: one side changes a signature, the other adds calls.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::cell::Cell;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    Ts,
    Python,
    Go,
}

/// The parameters of the function under change.
#[derive(Debug, Clone, Copy)]
struct Shape {
    req: usize,
    opt: usize,
    rest: bool,
    kwonly: bool,
}

impl Shape {
    fn max(self) -> Option<usize> {
        (!self.rest).then_some(self.req + self.opt)
    }

    fn accepts(self, n: usize) -> bool {
        n >= self.req && self.max().map_or(true, |m| n <= m)
    }

    /// `n` moved into the accepted range.
    fn fit(self, n: usize) -> usize {
        let span = self.max().unwrap_or(6) - self.req + 1;
        self.req + n % span
    }

    fn params(self, lang: Lang) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0..self.req {
            out.push(match lang {
                Lang::Ts => format!("a{i}: number"),
                Lang::Python => format!("a{i}"),
                Lang::Go => format!("a{i} int"),
            });
        }
        for i in 0..self.opt {
            out.push(match lang {
                Lang::Ts if i % 2 == 0 => format!("b{i}?: number"),
                Lang::Ts => format!("b{i} = 1"),
                _ => format!("b{i}=1"),
            });
        }
        if self.rest {
            out.push(
                match lang {
                    Lang::Ts => "...rest: number[]",
                    Lang::Python => "*rest",
                    Lang::Go => "rest ...int",
                }
                .to_string(),
            );
        }
        if self.kwonly {
            if !self.rest {
                out.push("*".to_string());
            }
            out.push("key=1".to_string());
        }
        out
    }
}

#[derive(Debug, Clone, Copy)]
enum Added {
    Required,
    Optional,
    Rest,
    KeywordOnly,
}

#[derive(Debug, Clone, Copy)]
enum Form {
    Param,
    Local,
    Loop,
}

#[derive(Debug, Clone, Copy)]
enum Call {
    Plain(usize),
    Spread(usize),
    /// Python only; plain elsewhere.
    Keyword(usize),
    /// A local hides the function; plain for methods.
    Shadowed(usize, Form),
    /// A local of the name that does not reach the call.
    Decoy(usize),
}

#[derive(Debug, Clone)]
struct Scenario {
    lang: Lang,
    method: bool,
    old: Shape,
    new: Shape,
    removal: bool,
    /// The side that changes the signature.
    side: MergeSide,
    two_files: bool,
    /// The argument count of the call base already has.
    base_call: usize,
    calls: Vec<Call>,
}

fn call() -> impl Strategy<Value = Call> {
    let form = prop_oneof![Just(Form::Param), Just(Form::Local), Just(Form::Loop)];
    prop_oneof![
        4 => (0usize..=6).prop_map(Call::Plain),
        1 => (0usize..=6).prop_map(Call::Spread),
        1 => (0usize..=6).prop_map(Call::Keyword),
        2 => (0usize..=6, form).prop_map(|(n, f)| Call::Shadowed(n, f)),
        1 => (0usize..=6).prop_map(Call::Decoy),
    ]
}

fn scenario() -> impl Strategy<Value = Scenario> {
    let added = prop_oneof![
        4 => Just(Added::Required),
        2 => Just(Added::Optional),
        1 => Just(Added::Rest),
        1 => Just(Added::KeywordOnly),
    ];
    (
        prop_oneof![Just(Lang::Ts), Just(Lang::Python), Just(Lang::Go)],
        (
            0usize..=3,
            0usize..=2,
            prop::bool::weighted(0.2),
            any::<bool>(),
        ),
        added,
        any::<[bool; 4]>(),
        0usize..=6,
        prop::bool::weighted(0.75),
        prop::collection::vec(call(), 1..=5),
    )
        .prop_map(|(lang, shape, added, flags, base_call, tame, calls)| {
            let [method, removal, ours, two_files] = flags;
            let (req, opt, rest, kwonly) = shape;
            let mut small = Shape {
                req,
                opt: if lang == Lang::Go { 0 } else { opt },
                rest,
                kwonly: kwonly && lang == Lang::Python,
            };
            let mut large = small;
            match added {
                Added::Optional if lang != Lang::Go => large.opt += 1,
                Added::Rest => {
                    small.rest = false;
                    large.rest = true;
                }
                Added::KeywordOnly if lang == Lang::Python => {
                    small.kwonly = false;
                    large.kwonly = true;
                }
                _ => large.req += 1,
            }
            let (old, new) = if removal {
                (large, small)
            } else {
                (small, large)
            };
            let calls = calls
                .into_iter()
                .map(|c| match c {
                    Call::Keyword(n) if lang != Lang::Python => Call::Plain(n),
                    Call::Shadowed(n, _) if method => Call::Plain(n),
                    c => c,
                })
                .map(|c| match c {
                    // Mostly inside the old range: one plain call outside
                    // it silences the check.
                    Call::Plain(n) if tame => Call::Plain(old.fit(n)),
                    Call::Decoy(n) if tame => Call::Decoy(old.fit(n)),
                    c => c,
                })
                .collect();
            Scenario {
                lang,
                method,
                old,
                new,
                removal,
                side: if ours {
                    MergeSide::Ours
                } else {
                    MergeSide::Theirs
                },
                two_files,
                base_call: old.fit(base_call),
                calls,
            }
        })
}

const NAME: &str = "run";

impl Scenario {
    fn definition(&self, shape: Shape) -> String {
        let mut params = shape.params(self.lang);
        if self.method && self.lang == Lang::Python {
            params.insert(0, "self".to_string());
        }
        let params = params.join(", ");
        match (self.lang, self.method) {
            (Lang::Ts, false) => {
                format!("export function {NAME}({params}): number {{\n  return 0;\n}}\n")
            }
            (Lang::Ts, true) => format!(
                "export class C {{\n  {NAME}({params}): number {{\n    return 0;\n  }}\n}}\n"
            ),
            (Lang::Python, false) => format!("def {NAME}({params}):\n    return 0\n"),
            (Lang::Python, true) => {
                format!("class C:\n    def {NAME}({params}):\n        return 0\n")
            }
            (Lang::Go, false) => format!("func {NAME}({params}) int {{\n\treturn 0\n}}\n"),
            (Lang::Go, true) => {
                format!("type C struct{{}}\n\nfunc (c C) {NAME}({params}) int {{\n\treturn 0\n}}\n")
            }
        }
    }

    /// A new function `caller{i}` that makes `call`.
    fn caller(&self, i: usize, call: Call) -> String {
        let (Call::Plain(n)
        | Call::Spread(n)
        | Call::Keyword(n)
        | Call::Shadowed(n, _)
        | Call::Decoy(n)) = call;
        let mut args: Vec<String> = (1..=n).map(|a| a.to_string()).collect();
        match (call, self.lang) {
            (Call::Spread(_), Lang::Ts) => args.push("...xs".to_string()),
            (Call::Spread(_), Lang::Python) => args.push("*xs".to_string()),
            (Call::Spread(_), Lang::Go) => args.push("xs...".to_string()),
            (Call::Keyword(_), _) => args.push("key=2".to_string()),
            _ => {}
        }
        let receiver = if self.method { "c." } else { "" };
        let expr = format!("{receiver}{NAME}({})", args.join(", "));
        let form = match call {
            Call::Shadowed(_, form) => Some(form),
            _ => None,
        };
        let decoy = matches!(call, Call::Decoy(_));
        let (mut params, mut body): (Vec<String>, String) = Default::default();
        match self.lang {
            Lang::Ts => {
                params.push("xs: number[]".to_string());
                if self.method {
                    params.push("c: C".to_string());
                }
                match form {
                    Some(Form::Param) => params.push(format!("{NAME}: any")),
                    Some(Form::Local) => body = format!("  const {NAME}: any = pick();\n"),
                    Some(Form::Loop) => {
                        body = format!("  for (const {NAME} of items) {{\n    {expr};\n  }}\n");
                    }
                    None if decoy && self.method => {
                        body = format!("  const {NAME} = 1;\n  use({NAME});\n");
                    }
                    None if decoy => {
                        body = format!("  {{\n    const {NAME} = 1;\n    use({NAME});\n  }}\n");
                    }
                    None => {}
                }
                if !matches!(form, Some(Form::Loop)) {
                    body += &format!("  return {expr};\n");
                }
                format!(
                    "export function caller{i}({}) {{\n{body}}}\n",
                    params.join(", ")
                )
            }
            Lang::Python => {
                params.push("xs".to_string());
                if self.method {
                    params.push("c".to_string());
                }
                match form {
                    Some(Form::Param) => params.push(NAME.to_string()),
                    Some(Form::Local) => body = format!("    {NAME} = pick()\n"),
                    Some(Form::Loop) => {
                        body = format!("    for {NAME} in items:\n        {expr}\n");
                    }
                    None if decoy && self.method => {
                        body = format!("    {NAME} = 1\n    use({NAME})\n");
                    }
                    None if decoy => body = format!("    use([{NAME} for {NAME} in xs])\n"),
                    None => {}
                }
                if !matches!(form, Some(Form::Loop)) {
                    body += &format!("    return {expr}\n");
                }
                format!("def caller{i}({}):\n{body}", params.join(", "))
            }
            Lang::Go => {
                params.push("xs []int".to_string());
                if self.method {
                    params.push("c C".to_string());
                }
                match form {
                    Some(Form::Param) => params.push(format!("{NAME} func(...int) int")),
                    Some(Form::Local) => body = format!("\t{NAME} := pick()\n"),
                    Some(Form::Loop) => {
                        body = format!("\tfor _, {NAME} := range items {{\n\t\t{expr}\n\t}}\n");
                    }
                    None if decoy && self.method => {
                        body = format!("\t{NAME} := 1\n\tuse({NAME})\n");
                    }
                    None if decoy => {
                        body = format!(
                            "\tif len(xs) > 0 {{\n\t\t{NAME} := 1\n\t\tuse({NAME})\n\t}}\n"
                        );
                    }
                    None => {}
                }
                body += &if matches!(form, Some(Form::Loop)) {
                    "\treturn 0\n".to_string()
                } else {
                    format!("\treturn {expr}\n")
                };
                format!("func caller{i}({}) int {{\n{body}}}\n", params.join(", "))
            }
        }
    }

    /// The file with the definition and the one with the callers, which is
    /// the same one unless `two_files`.
    fn paths(&self) -> (&'static str, &'static str) {
        match (self.lang, self.two_files) {
            (Lang::Ts, false) => ("src/lib.ts", "src/lib.ts"),
            (Lang::Ts, true) => ("src/lib.ts", "src/app.ts"),
            (Lang::Python, false) => ("lib.py", "lib.py"),
            (Lang::Python, true) => ("lib.py", "app.py"),
            (Lang::Go, false) => ("lib/lib.go", "lib/lib.go"),
            (Lang::Go, true) => ("lib/lib.go", "lib/app.go"),
        }
    }

    /// One version's files.
    fn version(&self, changed: bool, added: bool) -> Vec<String> {
        let shape = if changed { self.new } else { self.old };
        // The side that changes the signature repairs the call it sees.
        let own = if shape.accepts(self.base_call) {
            self.base_call
        } else {
            shape.req
        };
        let mut callers = vec![self.caller(0, Call::Plain(own))];
        if added {
            callers.extend(
                self.calls
                    .iter()
                    .enumerate()
                    .map(|(i, &c)| self.caller(i + 1, c)),
            );
        }
        let callers = callers.join("\n\n");
        let definition = self.definition(shape);
        let package = if self.lang == Lang::Go {
            "package lib\n\n"
        } else {
            ""
        };
        if !self.two_files {
            return vec![format!("{package}{definition}\n\n{callers}")];
        }
        let symbol = if self.method { "C" } else { NAME };
        let head = match self.lang {
            Lang::Ts => format!("import {{ {symbol} }} from \"./lib\";\n\n"),
            Lang::Python => format!("from lib import {symbol}\n\n\n"),
            Lang::Go => package.to_string(),
        };
        vec![format!("{package}{definition}"), format!("{head}{callers}")]
    }

    /// Base, ours, theirs and merged, each as one text per file.
    fn versions(&self) -> [Vec<String>; 4] {
        let base = self.version(false, false);
        let changing = self.version(true, false);
        let calling = self.version(false, true);
        let merged = self.version(true, true);
        match self.side {
            MergeSide::Ours => [base, changing, calling, merged],
            MergeSide::Theirs => [base, calling, changing, merged],
        }
    }

    /// The added calls the merged signature refuses, or 0 when one call is
    /// outside the old range too: the name is then ambiguous to the check.
    fn refused(&self) -> usize {
        let plain: Vec<usize> = self
            .calls
            .iter()
            .filter_map(|c| match *c {
                Call::Plain(n) | Call::Decoy(n) => Some(n),
                _ => None,
            })
            .collect();
        if plain.iter().any(|&n| !self.old.accepts(n)) {
            return 0;
        }
        plain.iter().filter(|&&n| !self.new.accepts(n)).count()
    }

    /// Whether some call that is not plain would be reported if it were.
    fn has_tempting_call(&self) -> bool {
        self.calls.iter().any(|c| match *c {
            Call::Spread(n) | Call::Keyword(n) | Call::Shadowed(n, _) => {
                self.old.accepts(n) && !self.new.accepts(n)
            }
            _ => false,
        })
    }
}

fn arity(s: &Scenario, versions: &[Vec<String>; 4]) -> Vec<Finding> {
    let (lib, app) = s.paths();
    let [base, ours, theirs, merged] = versions;
    let files: Vec<FileVersions> = [lib, app]
        .into_iter()
        .take(base.len())
        .enumerate()
        .map(|(i, path)| FileVersions {
            path,
            base: &base[i],
            ours: &ours[i],
            theirs: &theirs[i],
            merged: &merged[i],
        })
        .collect();
    let mut findings = check_merge(&files);
    findings.retain(|f| f.kind == FindingKind::ArityMismatch);
    findings
}

#[test]
fn flags_exactly_the_refused_calls() {
    let config = config();
    let cases = config.cases;
    let bump = |c: &Cell<u32>| c.set(c.get() + 1);
    let found: [Cell<u32>; 3] = Default::default();
    let (removals, methods, tempting) = (Cell::new(0), Cell::new(0), Cell::new(0));
    TestRunner::new(config)
        .run(&scenario(), |s| {
            let versions = s.versions();
            let findings = arity(&s, &versions);
            let refused = s.refused();
            let merged = versions[3].join("\n---\n");
            // Either outcome below fails if such a call is counted.
            if s.has_tempting_call() {
                bump(&tempting);
            }
            if refused == 0 {
                prop_assert!(findings.is_empty(), "{findings:#?}\n{merged}");
                return Ok(());
            }
            prop_assert_eq!(findings.len(), 1, "{:#?}\n{}", findings, merged);
            let f = &findings[0];
            prop_assert_eq!(&f.symbol, NAME);
            prop_assert_eq!(f.side, Some(s.side));
            prop_assert_eq!(f.path.as_deref(), Some(s.paths().1));
            let plural = if refused == 1 { "" } else { "s" };
            let count = format!("added {refused} call{plural} with");
            prop_assert!(f.message.contains(&count), "{}\n{merged}", f.message);
            bump(&found[s.lang as usize]);
            if s.removal {
                bump(&removals);
            }
            if s.method {
                bump(&methods);
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    // The generator must reach both outcomes, not pass vacuously.
    let reached = [
        ("TypeScript findings", &found[0], 40),
        ("Python findings", &found[1], 40),
        ("Go findings", &found[2], 40),
        ("removals", &removals, 40),
        ("methods", &methods, 20),
        ("spread, keyword or shadowed calls to ignore", &tempting, 40),
    ];
    for (what, count, share) in reached {
        let count = count.get();
        assert!(count >= cases / share, "{what}: only {count} of {cases}");
    }
}

proptest! {
    #![proptest_config(config())]

    /// Truncated and garbage text in any version never panics.
    #[test]
    fn damaged_inputs(
        s in scenario(),
        version in 0usize..4,
        file in any::<prop::sample::Index>(),
        at in any::<prop::sample::Index>(),
        garbage in prop::option::of("[\\[\\](){}'\"`:,.*=é✓\n\t a-z]{1,12}"),
    ) {
        let mut versions = s.versions();
        let files = &mut versions[version];
        let file = file.index(files.len());
        let text = &mut files[file];
        let mut at = at.index(text.len() + 1);
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        match garbage {
            Some(g) => text.insert_str(at, &g),
            None => text.truncate(at),
        }
        arity(&s, &versions);
    }
}
