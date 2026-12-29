//! A clean line merge can silently lose the binding for a distant new read.
use proptest::{strategy::ValueTree, test_runner::TestRunner};
use yonk_core::{line::merge_lines, merge_files, MergeOutcome};

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};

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
#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    Import,
    Function,
    Constant,
}
use Target::*;
#[derive(Debug, Clone, Copy, PartialEq)]
enum Use {
    Call,
    Member,
    List,
    Argument,
    Comment,
    StringLiteral,
    Parameter,
    Local,
    Field,
    Key,
    Rebind,
    // Reads right beside a local of the same name, which doesn't reach them.
    ExpressionName,
    Comprehension,
    ClassBody,
    TypeSwitch,
    RangeClause,
    Receive,
    LocalImport,
    NestedGlobal,
    GlobalList,
    GlobalLambda,
    ComputedMethod,
    // Go: the import is only the package of a type.
    TypeVar,
    TypeLiteral,
}
use Use::*;

#[derive(Debug, Clone)]
struct File {
    path: &'static str,
    target: Target,
    usage: Use,
    rename: bool,
    count: u8,
    site: u8,
    extra: bool,
    noise: u8,
}
fn files(control: bool) -> impl Strategy<Value = File> {
    (
        prop::sample::select(vec!["x.ts", "x.py", "x.go"]),
        prop::sample::select(vec![Import, Function, Constant]),
        0..60u8,
        any::<bool>(),
        1..=4u8,
        2..=5u8,
        any::<bool>(),
        if control { 0..=31u8 } else { 0..=255u8 },
    )
        .prop_map(
            move |(path, target, k, rename, count, site, extra, noise)| {
                // For a removed import, a shadow, member or key of its name
                // already conflicted before this bead (the import checks
                // ignore scope), so those controls are left out. Go has no
                // import that binds a removed function or constant again.
                let choices: &[Use] = match (control, target, path) {
                    (false, Import, "x.go") => &[Member, TypeVar, TypeLiteral],
                    // The last shapes of each are drawn for definitions only.
                    (false, Import, "x.ts") => &[Call, Member, List, Argument, ExpressionName],
                    (false, Import, "x.py") => {
                        &[Call, Member, List, Argument, Comprehension, ClassBody]
                    }
                    (false, _, "x.ts") => {
                        &[Call, Member, List, Argument, ExpressionName, ComputedMethod]
                    }
                    (false, _, "x.py") => &[
                        Call,
                        Member,
                        List,
                        Argument,
                        Comprehension,
                        ClassBody,
                        LocalImport,
                        NestedGlobal,
                        GlobalList,
                        GlobalLambda,
                    ],
                    (false, _, _) => &[
                        Call,
                        Member,
                        List,
                        Argument,
                        TypeSwitch,
                        RangeClause,
                        Receive,
                    ],
                    (true, Import, _) => &[Comment, StringLiteral, Rebind],
                    (true, _, "x.go") => &[Comment, StringLiteral, Parameter, Local, Field, Key],
                    _ => &[Comment, StringLiteral, Parameter, Local, Field, Key, Rebind],
                };
                let usage = choices[k as usize % choices.len()];
                File {
                    path,
                    target,
                    usage,
                    rename: rename && usage != Rebind,
                    count,
                    site,
                    extra,
                    // One older false conflict is left out: an aliased import
                    // that only mentions a removed definition (noise 16,
                    // `import { run as enc }`) beside a parameter, local,
                    // field or key of that name. It conflicted before this
                    // bead too (the import units are picked by mention).
                    noise: if control && matches!(usage, Parameter | Local | Field | Key) {
                        noise & !16
                    } else {
                        noise
                    },
                }
            },
        )
}

impl File {
    fn name(&self) -> &'static str {
        match self.target {
            Import => "codec",
            Function => "run",
            Constant => "limit",
        }
    }
    fn import(&self, n: &str, alias: &str) -> String {
        let spec = if alias.is_empty() {
            n.into()
        } else {
            format!("{n} as {alias}")
        };
        match self.path {
            "x.ts" => format!("import {{ {spec} }} from './{n}';\n"),
            "x.py" => format!("from pkg import {spec}\n"),
            _ => format!("import {alias} \"example.com/{n}\"\n").replace("  ", " "),
        }
    }
    fn constant(&self, n: &str) -> String {
        match self.path {
            "x.py" => format!("{n} = 42\n"),
            "x.go" => format!("const {n} = 42\n"),
            _ => format!("const {n} = 42;\n"),
        }
    }
    fn function(&self, n: &str, param: &str, body: &str) -> String {
        match self.path {
            "x.py" => format!("def {n}({param}):\n    {body}\n"),
            "x.go" => {
                let ty = if param.is_empty() { "" } else { " func(int)" };
                format!("func {n}({param}{ty}) {{\n    {body}\n}}\n")
            }
            _ => format!("function {n}({param}) {{\n    {body}\n}}\n"),
        }
    }
    fn binding(&self, rename: bool) -> String {
        let original = self.name();
        let new = format!("{original}2");
        let n = if rename { &new } else { original };
        match self.target {
            Import => self.import(original, if rename { n } else { "" }),
            Function => self.function(n, "x", "g(x)"),
            Constant => self.constant(n),
        }
    }
    fn list(&self) -> String {
        let n = self.name();
        if self.path == "x.go" {
            format!("g([]any{{{n}}})")
        } else {
            format!("g([{n}])")
        }
    }
    /// The target's own kind of use: `run(1)`, `g(limit)`, `codec.Enc(1)`.
    fn real_use(&self) -> String {
        let n = self.name();
        match self.target {
            Import => format!("{n}.Enc(1)"),
            Function => format!("{n}(1)"),
            Constant => format!("g({n})"),
        }
    }
    fn added(&self) -> String {
        let n = self.name();
        let comment = if self.path == "x.py" { "#" } else { "//" };
        let real = self.real_use();
        // The value the real use reads, for a position that wants one.
        let value = match self.target {
            Constant => n.to_string(),
            _ => real.clone(),
        };
        match self.usage {
            ExpressionName => format!("const h = function {n}() {{}}\n    {real}"),
            Comprehension => format!("g([{n} for {n} in {value}])"),
            // The class sits inside the function.
            ClassBody => format!("class C:\n        {n} = {value}"),
            TypeSwitch => format!(
                "switch {n} := any({value}).(type) {{\n    default:\n        g({n})\n    }}"
            ),
            RangeClause => format!("for {n} := range {value} {{\n        g({n})\n    }}"),
            Receive => format!("select {{\n    case {n} := <-{value}:\n        g({n})\n    }}"),
            // The module's path names it, which binds nothing.
            LocalImport => format!("from {n} import h\n    {real}"),
            // `global` reaches past the enclosing function's local.
            GlobalLambda => {
                format!("{n} = 1\n    def c():\n        global {n}\n        return lambda: {real}")
            }
            GlobalList => format!(
                "{n} = 1\n    def c():\n        global {n}\n        return [{real} for z in y]"
            ),
            NestedGlobal => {
                format!("{n} = 1\n\n    def b():\n        global {n}\n        return {real}")
            }
            // The parameter doesn't reach the method's computed name.
            ComputedMethod => format!("class C {{\n        [{real}]({n}) {{}}\n    }}"),
            TypeVar => format!("var x {n}.T"),
            TypeLiteral => format!("g({n}.T{{}})"),
            Call => format!("{n}(1)"),
            Member => format!("{n}.Enc(1)"),
            Argument | Rebind => format!("g({n})"),
            List | Parameter => self.list(),
            Local => {
                let op = match self.path {
                    "x.py" => "=",
                    "x.go" => ":=",
                    _ => "=",
                };
                let prefix = if self.path == "x.ts" { "let " } else { "" };
                format!("{prefix}{n} {op} 7\n    {}", self.list())
            }
            Comment => format!("{comment} {n}(1)"),
            StringLiteral => format!("g(\"{n}(1)\")"),
            Field => format!("g(j.{n})"),
            Key => match self.path {
                "x.go" => format!("g(Item{{{n}: 1}})"),
                "x.py" => format!("g({n}=1)"),
                _ => format!("g({{{n}: 1}})"),
            },
        }
    }
    fn render(&self, remove: bool, add: bool) -> String {
        let n = self.name();
        let mut s = String::new();
        if self.path == "x.go" {
            s.push_str("package p\n")
        }
        let rebound = add && self.usage == Rebind;
        let alias = self.target != Import && self.noise & 16 != 0;
        if alias {
            s.push_str(&if self.path == "x.py" {
                format!("import pkg.{n}\n")
            } else {
                self.import(n, "enc")
            })
        }
        for i in (u8::from(self.target == Import) + u8::from(alias))..self.count {
            s.push_str(&self.import(&format!("lib{i}"), ""))
        }
        if add && self.extra {
            s.push_str(&self.import("extra", ""))
        }
        if rebound && self.target != Import {
            s.push_str(&self.import(n, ""))
        }
        if self.target != Import {
            s.push_str(&self.constant("header"))
        }
        if !rebound && (!remove || self.rename) {
            s.push_str(&self.binding(remove))
        }
        s.push_str(&self.constant("anchor"));
        for i in 0..=5 {
            let here = add && i == self.site;
            if i == 5 && !here {
                break;
            }
            let mut body = format!("g({i}0)\n    g({i}1)\n    g({i}2)", i = i + 1);
            if i == 0 && (!remove || self.rename) {
                let suffix = if remove { "2" } else { "" };
                let old = match self.target {
                    Import => format!("{n}{suffix}.Enc(0)"),
                    Function => format!("{n}{suffix}(0)"),
                    Constant => format!("g({n}{suffix})"),
                };
                body += &format!("\n    {old}");
            }
            if here {
                body += &format!("\n    {}", self.added())
            }
            let param = if here && self.usage == Parameter {
                n
            } else {
                ""
            };
            s += &self.function(&format!("f{i}"), param, &body);
        }
        s += &self.constant("tail");
        if rebound && self.target == Import {
            s += &self.constant(n)
        }
        let comment = if self.path == "x.py" { "#" } else { "//" };
        if self.noise & 1 != 0 {
            s += &format!("{comment} {n}(1)\n")
        }
        if self.noise & 2 != 0 {
            s += &self.function("literal", "", &format!("g(\"{n}(1)\")"))
        }
        if self.noise & 4 != 0 {
            s += &self.function("field", "", &format!("g(j.{n})"))
        }
        if self.noise & 8 != 0 {
            s += &self.function("shadow", n, &format!("{n}(1)"))
        }
        // Unrelated names survive deletion on both sides. Mistaking one
        // for a read on the removing side suppresses the conflict.
        if self.target != Import {
            match (self.path, self.noise >> 5) {
                ("x.ts", 1) => s += &format!("export {{ {n} }} from './{n}';\n"),
                ("x.ts", 2) => s += &format!("type M = {{ [{n}: string]: number }};\n"),
                ("x.ts", 3) => {
                    s += &format!("function v(c) {{ if (c) {{ var {n} = 1 }} return {n} }}\n")
                }
                ("x.py", 5) => s += &format!("class V:\n    if c:\n        def {n}(self): pass\n    else:\n        def {n}(self): pass\n    y = {n}\n"),
                ("x.py", 6) => s += &format!("class V:\n    try:\n        from m import {n}\n    except E:\n        {n} = None\n    y = {n}\n"),
                ("x.py", 7) => s += &format!("class V:\n    with c:\n        {n} = 1\n    y = {n}\n"),
                ("x.py", 4) => {
                    s += &format!("def m(v):\n    match v:\n        case {n}: return {n}\n")
                }
                _ => {}
            }
        }
        s
    }
    fn versions(&self) -> [String; 3] {
        [
            self.render(false, false),
            self.render(true, false),
            self.render(false, true),
        ]
    }
    fn merge(&self, b: &str, o: &str, t: &str) -> MergeOutcome {
        merge_files(self.path.as_ref(), b, o, t, &Default::default()).unwrap()
    }
    fn identities(&self, b: &str, x: &str) {
        for (o, t) in [(b, x), (x, b), (x, x)] {
            let r = self.merge(b, o, t);
            assert_eq!(r.conflicts(), 0);
            assert_eq!(r.text(), x)
        }
    }
    fn check(&self, control: bool) {
        let [b, o, t] = self.versions();
        for x in [&o, &t] {
            self.identities(&b, x)
        }
        let mut first = None;
        for (left, right, keep_left) in [(&o, &t, false), (&t, &o, true)] {
            let clean = merge_lines(&b, left, right, &Default::default()).is_clean();
            let r = self.merge(&b, left, right);
            let conflict = r.conflicts() > 0;
            assert_eq!(*first.get_or_insert(conflict), conflict);
            if control {
                assert!(!clean || !conflict, "{r:?}");
                continue;
            }
            assert!(conflict, "{}", r.text());
            if clean {
                let result = resolve(r.text(), keep_left);
                // Exact generated declaration, including the alias-free import spec.
                assert!(result.contains(&self.binding(false)), "{result}");
                assert!(
                    result.contains(&format!("    {}\n", self.added())),
                    "{result}"
                );
            }
        }
    }
}
fn resolve(text: &str, left: bool) -> String {
    let mut keep = true;
    let mut out = String::new();
    for l in text.split_inclusive('\n') {
        if l.starts_with("<<<<<<<") {
            keep = left
        } else if l.starts_with("|||||||") {
            keep = false
        } else if l.starts_with("=======") {
            keep = !left
        } else if l.starts_with(">>>>>>>") {
            keep = true
        } else if keep {
            out += l
        }
    }
    for m in ["<<<<<<<", "|||||||", "=======", ">>>>>>>"] {
        assert!(!out.contains(m))
    }
    out
}
fn check_damage(f: File, offset: usize, damage: u8) {
    for pos in 0..3 {
        let mut v = f.versions();
        let x = &mut v[pos];
        let at = x
            .char_indices()
            .nth(offset % (x.chars().count() + 1))
            .map_or(x.len(), |(i, _)| i);
        match damage {
            0 => x.truncate(at),
            1 => x.insert_str(at, "[}\r'é\n<<<<<<< ours\n=======\n>>>>>>> theirs\n"),
            _ => {
                let line = x
                    .split_inclusive('\n')
                    .nth(offset % x.lines().count())
                    .unwrap()
                    .to_owned();
                x.insert_str(0, &line);
            }
        }
        let [b, o, t] = &v;
        for side in [o, t] {
            f.identities(b, side)
        }
        assert_eq!(
            f.merge(b, o, t).conflicts() > 0,
            f.merge(b, t, o).conflicts() > 0
        );
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn removed_binding_is_never_clean(f in files(false)) {
        f.check(false);
    }

    #[test]
    fn controls_stay_clean(f in files(true)) {
        f.check(true);
    }

    #[test]
    fn damaged_inputs(f in files(false), offset in 0..1000usize, damage in 0..3u8) {
        check_damage(f, offset, damage);
    }
}

#[test]
fn generator_reaches_the_rule() {
    let mut runner = TestRunner::new(config());
    for path in ["x.ts", "x.py", "x.go"] {
        for target in [Import, Function, Constant] {
            for control in [false, true] {
                let mut hits = 0;
                for _ in 0..48 {
                    let mut f = files(control).new_tree(&mut runner).unwrap().current();
                    f.path = path;
                    f.target = target;
                    if control {
                        f.usage = Comment
                    } else if path == "x.go" && target == Import {
                        f.usage = Member
                    } else if matches!(
                        f.usage,
                        ExpressionName
                            | Comprehension
                            | ClassBody
                            | TypeSwitch
                            | RangeClause
                            | Receive
                            | LocalImport
                            | NestedGlobal
                            | GlobalList
                            | GlobalLambda
                            | ComputedMethod
                            | TypeVar
                            | TypeLiteral
                    ) {
                        // Drawn for another language: counted below.
                        f.usage = Call
                    }
                    let [b, o, t] = f.versions();
                    if merge_lines(&b, &o, &t, &Default::default()).is_clean()
                        && (f.merge(&b, &o, &t).conflicts() == 0) == control
                    {
                        hits += 1
                    }
                }
                assert!(hits >= 10, "{path} {target:?} {control} {hits}");
            }
        }
    }
}

#[test]
fn generator_reaches_reads_beside_a_local() {
    let mut runner = TestRunner::new(config());
    for (path, usage) in [
        ("x.ts", ExpressionName),
        ("x.py", Comprehension),
        ("x.py", ClassBody),
        ("x.go", TypeSwitch),
        ("x.go", RangeClause),
        ("x.go", Receive),
        ("x.py", LocalImport),
        ("x.py", NestedGlobal),
        ("x.py", GlobalList),
        ("x.py", GlobalLambda),
        ("x.ts", ComputedMethod),
    ] {
        for target in [Function, Constant] {
            let mut f = files(false).new_tree(&mut runner).unwrap().current();
            (f.path, f.target, f.usage) = (path, target, usage);
            for site in 2..=5 {
                f.site = site;
                let [b, o, t] = f.versions();
                assert!(
                    merge_lines(&b, &o, &t, &Default::default()).is_clean(),
                    "{path} {usage:?}"
                );
                f.check(false);
            }
        }
    }
    // And the random choice picks each of them.
    let mut seen = Vec::new();
    for _ in 0..512 {
        let f = files(false).new_tree(&mut runner).unwrap().current();
        if !seen.contains(&f.usage) {
            seen.push(f.usage);
        }
    }
    for usage in [
        ExpressionName,
        Comprehension,
        ClassBody,
        TypeSwitch,
        RangeClause,
        Receive,
        LocalImport,
        NestedGlobal,
        GlobalList,
        GlobalLambda,
        ComputedMethod,
    ] {
        assert!(seen.contains(&usage), "{usage:?}");
    }
}

#[test]
fn generator_reaches_type_only_uses() {
    let mut runner = TestRunner::new(config());
    for usage in [TypeVar, TypeLiteral] {
        for rename in [false, true] {
            for noise in [0, 4, 8] {
                for site in 2..=5 {
                    let mut f = files(false).new_tree(&mut runner).unwrap().current();
                    (f.path, f.target, f.usage) = ("x.go", Import, usage);
                    (f.rename, f.noise, f.site) = (rename, noise, site);
                    // An import added beside the removed one conflicts in git.
                    f.extra = false;
                    let [b, o, t] = f.versions();
                    assert!(
                        merge_lines(&b, &o, &t, &Default::default()).is_clean(),
                        "{f:?}"
                    );
                    f.check(false);
                }
            }
        }
    }
    // And the random choice picks each of them.
    let seen: Vec<Use> = (0..512)
        .map(|_| files(false).new_tree(&mut runner).unwrap().current().usage)
        .collect();
    for usage in [TypeVar, TypeLiteral] {
        assert!(seen.contains(&usage), "{usage:?}");
    }
}

#[test]
fn generator_reaches_reads_after_removal() {
    let mut runner = TestRunner::new(config());
    for (path, noise) in [
        ("x.ts", 32),
        ("x.ts", 64),
        ("x.ts", 96),
        ("x.py", 160),
        ("x.py", 192),
        ("x.py", 224),
        ("x.py", 128),
    ] {
        for target in [Function, Constant] {
            let mut f = files(false).new_tree(&mut runner).unwrap().current();
            (f.path, f.noise, f.target, f.usage, f.rename, f.extra) =
                (path, noise, target, Argument, false, false);
            let [b, o, t] = f.versions();
            assert!(merge_lines(&b, &o, &t, &Default::default()).is_clean());
            f.check(false);
        }
    }
}
