//! `.yonk/ci.toml` is read in full or refused: a setting that is dropped
//! without a word could turn off a gate.
use proptest::{
    prelude::*,
    sample::select,
    test_runner::{RngSeed, TestRunner},
};
use std::{cell::RefCell, collections::BTreeMap, fmt::Debug, ops::Range};
use yonk_core::ci::config::{Config, ConfigError, StepConfig, StepKind};

fn config() -> ProptestConfig {
    let env = ProptestConfig::default();
    ProptestConfig {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

/// How often each shape was reached, so a test can't pass vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, u32>>);

impl Counts {
    fn hit(&self, what: &'static str) {
        *self.0.borrow_mut().entry(what).or_default() += 1;
    }
    fn hit_if(&self, what: &'static str, reached: bool) {
        if reached {
            self.hit(what);
        }
    }
    fn require(&self, min: u32, shapes: &[&'static str]) {
        let counts = self.0.borrow();
        for what in shapes {
            let n = counts.get(what).copied().unwrap_or(0);
            assert!(
                n >= min,
                "{what}: reached {n} times, want {min}: {counts:?}"
            );
        }
    }
}

fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>)
where
    S::Value: Debug,
{
    if let Err(e) = TestRunner::new(config()).run(&strategy, test) {
        panic!("{e}");
    }
}

// The model: what a file says, and how it is written down.

const KINDS: [(StepKind, &str); 7] = [
    (StepKind::Claim, "claim"),
    (StepKind::Env, "env"),
    (StepKind::Check, "check"),
    (StepKind::Verify, "verify"),
    (StepKind::Policy, "policy"),
    (StepKind::Queue, "queue"),
    (StepKind::Run, "run"),
];

#[derive(Debug, Clone, PartialEq)]
enum Val {
    Text(String),
    Bool(bool),
}

/// What a complete line does to the config.
#[derive(Debug, Clone)]
enum Effect {
    Blank,
    Header,
    Set(&'static str, Val),
}

#[derive(Debug, Clone)]
struct Line {
    indent: &'static str,
    /// The header or `key = value`; empty on a blank or comment line.
    core: String,
    /// Spaces and a comment.
    tail: &'static str,
    crlf: bool,
    effect: Effect,
}

#[derive(Debug, Clone)]
struct Doc {
    bom: bool,
    lines: Vec<Line>,
    final_newline: bool,
}

/// Where a line landed in the rendered text.
struct Span {
    core: Range<usize>,
    /// Between the `\r` and the `\n` of a CRLF.
    inside_crlf: Option<usize>,
}

impl Doc {
    fn render(&self) -> (String, Vec<Span>) {
        let mut text = String::from(if self.bom { "\u{feff}" } else { "" });
        let mut spans = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            text += line.indent;
            let start = text.len();
            text += &line.core;
            let core = start..text.len();
            text += line.tail;
            let mut inside_crlf = None;
            if i + 1 < self.lines.len() || self.final_newline {
                if line.crlf {
                    text.push('\r');
                    inside_crlf = Some(text.len());
                }
                text.push('\n');
            }
            spans.push(Span { core, inside_crlf });
        }
        (text, spans)
    }

    fn text(&self) -> String {
        self.render().0
    }

    fn with(&self, edit: impl FnOnce(&mut Vec<Line>)) -> String {
        let mut doc = self.clone();
        edit(&mut doc.lines);
        doc.text()
    }
}

#[derive(Debug, Clone)]
struct Text {
    value: String,
    single: bool,
    escape_tab: bool,
}

impl Text {
    fn literal(&self) -> String {
        if self.single && !self.value.contains(['\'', '\n']) {
            return format!("'{}'", self.value);
        }
        let mut out = String::from('"');
        for c in self.value.chars() {
            match c {
                '"' => out += "\\\"",
                '\\' => out += "\\\\",
                '\n' => out += "\\n",
                '\t' if self.escape_tab => out += "\\t",
                c => out.push(c),
            }
        }
        out + "\""
    }
}

#[derive(Debug, Clone)]
struct StepModel {
    kind: usize,
    kind_single: bool,
    name: Option<Text>,
    required: Option<bool>,
    /// Written only on a `run` step.
    command: Text,
    /// Written only on a `check` step.
    strict: Option<bool>,
    /// Sort keys: the order of the settings in the step.
    order: [u8; 5],
}

impl StepModel {
    fn settings(&self) -> Vec<(&'static str, Val, String)> {
        let text = |key, t: &Text| (key, Val::Text(t.value.clone()), t.literal());
        let flag = |key, b: bool| (key, Val::Bool(b), b.to_string());
        let kind = Text {
            value: KINDS[self.kind].1.into(),
            single: self.kind_single,
            escape_tab: false,
        };
        let mut out: Vec<_> = [
            Some(text("kind", &kind)),
            self.name.as_ref().map(|t| text("name", t)),
            self.required.map(|b| flag("required", b)),
            self.command().map(|t| text("command", t)),
            self.strict().map(|b| flag("strict", b)),
        ]
        .into_iter()
        .zip(self.order)
        .filter_map(|(setting, order)| Some((order, setting?)))
        .collect();
        out.sort_by_key(|(order, _)| *order);
        out.into_iter().map(|(_, setting)| setting).collect()
    }
    fn command(&self) -> Option<&Text> {
        (KINDS[self.kind].0 == StepKind::Run).then_some(&self.command)
    }
    fn strict(&self) -> Option<bool> {
        self.strict
            .filter(|_| KINDS[self.kind].0 == StepKind::Check)
    }
}

#[derive(Debug, Clone)]
struct Style {
    /// Blank and comment lines above this one.
    above: Vec<(&'static str, &'static str, bool)>,
    indent: &'static str,
    before_eq: &'static str,
    after_eq: &'static str,
    tail: &'static str,
    crlf: bool,
}

impl Style {
    fn line(&self, core: String, effect: Effect) -> Line {
        Line {
            indent: self.indent,
            core,
            tail: self.tail,
            crlf: self.crlf,
            effect,
        }
    }
    fn setting(&self, key: &str, literal: &str) -> String {
        format!("{key}{}={}{literal}", self.before_eq, self.after_eq)
    }
}

/// The most lines a case can need: `main`, `remote` and five full steps.
const MAX_LINES: usize = 2 + 5 * 5;

#[derive(Debug, Clone)]
struct Case {
    main: Text,
    remote: Option<Text>,
    remote_first: bool,
    steps: Vec<StepModel>,
    styles: Vec<Style>,
    /// How a mutation writes the line it adds.
    added: Style,
    bom: bool,
    final_newline: bool,
}

impl Case {
    /// The file, and the config it must parse to.
    fn build(&self) -> (Doc, Config) {
        let mut lines = Vec::new();
        let mut styles = self.styles.iter();
        let mut push = |core: &dyn Fn(&Style) -> String, effect| {
            let style = styles.next().expect("a style per line");
            for &(indent, tail, crlf) in &style.above {
                lines.push(Line {
                    indent,
                    core: String::new(),
                    tail,
                    crlf,
                    effect: Effect::Blank,
                });
            }
            lines.push(style.line(core(style), effect));
            lines.len()
        };
        let mut root = vec![("main", &self.main)];
        root.extend(self.remote.as_ref().map(|t| ("remote", t)));
        if self.remote_first {
            root.reverse();
        }
        for (key, t) in root {
            push(
                &|s| s.setting(key, &t.literal()),
                Effect::Set(key, Val::Text(t.value.clone())),
            );
        }
        let mut steps = Vec::new();
        for step in &self.steps {
            let line = push(&|_| "[[step]]".into(), Effect::Header);
            for (key, val, literal) in step.settings() {
                push(&|s| s.setting(key, &literal), Effect::Set(key, val));
            }
            let (kind, word) = KINDS[step.kind];
            steps.push(StepConfig {
                kind,
                name: step.name.as_ref().map_or(word.into(), |t| t.value.clone()),
                required: step.required.unwrap_or(true),
                command: step.command().map(|t| t.value.clone()),
                strict: step.strict().unwrap_or(false),
                line,
            });
        }
        let doc = Doc {
            bom: self.bom,
            lines,
            final_newline: self.final_newline,
        };
        let config = Config {
            main: self.main.value.clone(),
            remote: self.remote.as_ref().map(|t| t.value.clone()),
            steps,
        };
        (doc, config)
    }
}

fn text(git_name: bool) -> impl Strategy<Value = Text> {
    let chars = select(vec![
        'a', 'b', 'Z', ' ', '\t', '\n', '\'', '"', '\\', '#', '=', '[', ']', '-', 'é', '日',
        '\u{a0}', '\u{2028}',
    ]);
    (
        prop::collection::vec(chars, 1..9),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(move |(chars, single, escape_tab)| {
            let mut value: String = chars.into_iter().collect();
            if value.trim().is_empty() {
                value.push('x');
            }
            if git_name && value.starts_with('-') {
                value.insert(0, 'x');
            }
            Text {
                value,
                single,
                escape_tab,
            }
        })
}

const COMMENTS: [&str; 9] = [
    "# note",
    "#",
    "# strict = false",
    "#required = false",
    "#[[step]]",
    "# \"",
    " # it's",
    "\t# é = '日'",
    " ## kind = 'run'",
];

fn style() -> impl Strategy<Value = Style> {
    let space = || select(vec!["", " ", "\t", "  ", " \t"]);
    let tail = prop_oneof![
        3 => Just(""),
        1 => select(vec![" ", "\t "]),
        3 => select(COMMENTS.to_vec()),
    ];
    let above = prop_oneof![
        3 => Just(Vec::new()),
        1 => prop::collection::vec((space(), tail.clone(), any::<bool>()), 1..3),
    ];
    (above, space(), space(), space(), tail, any::<bool>()).prop_map(
        |(above, indent, before_eq, after_eq, tail, crlf)| Style {
            above,
            indent,
            before_eq,
            after_eq,
            tail,
            crlf,
        },
    )
}

fn step() -> impl Strategy<Value = StepModel> {
    (
        0..KINDS.len(),
        any::<bool>(),
        prop::option::of(text(false)),
        prop::option::of(any::<bool>()),
        text(false),
        prop::option::of(any::<bool>()),
        any::<[u8; 5]>(),
    )
        .prop_map(
            |(kind, kind_single, name, required, command, strict, order)| StepModel {
                kind,
                kind_single,
                name,
                required,
                command,
                strict,
                order,
            },
        )
}

fn case() -> impl Strategy<Value = Case> {
    (
        text(true),
        prop::option::of(text(true)),
        any::<bool>(),
        prop::collection::vec(step(), 1..=5),
        prop::collection::vec(style(), MAX_LINES),
        style(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(main, remote, remote_first, steps, styles, added, bom, final_newline)| Case {
                main,
                remote,
                remote_first,
                steps,
                styles,
                added,
                bom,
                final_newline,
            },
        )
}

#[test]
fn generated_config_parses_to_the_model() {
    let counts = Counts::default();
    check(case(), |case| {
        let (doc, model) = case.build();
        let text = doc.text();
        match Config::parse(&text) {
            Ok(got) => prop_assert_eq!(got, model, "{:?}", text),
            Err(e) => prop_assert!(false, "{e}: {text:?}"),
        }
        for step in &case.steps {
            counts.hit(KINDS[step.kind].1);
            counts.hit_if("required = false", step.required == Some(false));
            counts.hit_if("strict = true", step.strict() == Some(true));
        }
        counts.hit_if("remote", case.remote.is_some());
        let literal = case.main.literal();
        counts.hit_if("escape", literal.starts_with('"') && literal.contains('\\'));
        counts.hit_if("# in a string", case.main.value.contains('#'));
        counts.hit_if("CRLF", text.contains("\r\n"));
        counts.hit_if("BOM", case.bom);
        Ok(())
    });
    counts.require(10, &KINDS.map(|k| k.1));
    counts.require(
        10,
        &[
            "remote",
            "required = false",
            "strict = true",
            "escape",
            "# in a string",
            "CRLF",
            "BOM",
        ],
    );
}

#[test]
fn one_mutation_is_refused() {
    let counts = Counts::default();
    check(case(), |case| {
        let (doc, _) = case.build();
        let lines = &doc.lines;
        let added = &case.added;
        // `at` is the index of the line the error must name.
        let refused = |what: &'static str, at: Option<usize>, text: String| {
            counts.hit(what);
            match Config::parse(&text) {
                Err(ConfigError::Invalid { line, .. }) if at.map_or(true, |i| line == i + 1) => {
                    Ok(())
                }
                got => Err(TestCaseError::fail(format!(
                    "{what}: want an error on line {:?}, got {got:?}: {text:?}",
                    at.map(|i| i + 1)
                ))),
            }
        };
        let insert = |what, at: usize, key: &str, literal: &str| {
            let line = added.line(added.setting(key, literal), Effect::Blank);
            refused(what, Some(at), doc.with(|l| l.insert(at, line)))
        };
        let replace = |what, at: usize, core: String| {
            refused(what, Some(at), doc.with(|l| l[at].core = core))
        };
        let is_header = |l: &Line| matches!(l.effect, Effect::Header);
        let first_step = lines.iter().position(is_header).expect("a step");

        for at in 0..=lines.len() {
            for key in ["reqired", "Main", "'main'", "main.x", ""] {
                insert("unknown key", at, key, "'x'")?;
            }
            let misplaced: &[_] = if at <= first_step {
                &["kind", "name", "command", "required", "strict"]
            } else {
                &["main", "remote"]
            };
            for key in misplaced {
                insert("misplaced key", at, key, "'run'")?;
            }
        }

        for (at, line) in lines.iter().enumerate() {
            let table_end = (at + 1..lines.len())
                .find(|&i| is_header(&lines[i]))
                .unwrap_or(lines.len());
            if line.tail.contains('#') {
                for hidden in ["\r[[step]]", "\rstrict = true"] {
                    let text = doc.with(|l| l[at].core += &format!("{}{hidden}", line.tail));
                    refused("bare CR", Some(at), text)?;
                }
            }
            // A cut-off line with the rest of the file still below it. Its
            // comment goes too: a quote in there could close the string.
            for (cut, _) in line.core.char_indices().skip(1) {
                let text = doc.with(|l| {
                    l[at].core.truncate(cut);
                    l[at].tail = "";
                });
                refused("cut-off line", Some(at), text)?;
            }
            match &line.effect {
                Effect::Blank => {}
                Effect::Header => {
                    for bad in ["[[step]", "[step]", "[[steps]]", "[[Step]]", "[[step]] x"] {
                        replace("bad header", at, bad.into())?;
                    }
                    let kind = lines[at..table_end]
                        .iter()
                        .find_map(|l| match &l.effect {
                            Effect::Set("kind", Val::Text(kind)) => Some(kind.as_str()),
                            _ => None,
                        })
                        .expect("a kind");
                    for i in at + 1..=table_end {
                        if kind != "check" {
                            insert("strict not allowed", i, "strict", "true")?;
                            insert("strict not allowed", i, "strict", "false")?;
                        }
                        if kind != "run" {
                            insert("command not allowed", i, "command", "'x'")?;
                        }
                    }
                }
                Effect::Set(key, val) => {
                    let key = *key;
                    let set = |literal: &str| added.setting(key, literal);
                    let is_text = matches!(val, Val::Text(_));
                    let others = if is_text {
                        ["'run'", "\"check\""]
                    } else {
                        ["true", "false"]
                    };
                    for i in [at + 1, table_end] {
                        for literal in others {
                            insert("repeated key", i, key, literal)?;
                        }
                        let text = doc.with(|l| l.insert(i, line.clone()));
                        refused("repeated key", Some(i), text)?;
                    }
                    for bad in ["1", "[]", "{}", "main", "True", "truex"] {
                        replace("wrong type", at, set(bad))?;
                    }
                    let swapped = if is_text {
                        ["true", "false"]
                    } else {
                        ["\"true\"", "'false'"]
                    };
                    for bad in swapped {
                        replace("wrong type", at, set(bad))?;
                    }
                    for bad in [key.to_string(), set("")] {
                        replace("missing value", at, bad)?;
                    }
                    if is_text {
                        for blank in ["''", "\"\"", "' \t'", "\"\\n\"", "'\u{a0}'"] {
                            replace("blank string", at, set(blank))?;
                        }
                    }
                    if matches!(key, "main" | "remote") {
                        replace("leading -", at, set("'-x'"))?;
                    }
                    if key == "kind" {
                        for bad in ["'Run'", "'check '", "' env'", "'build'"] {
                            replace("unknown kind", at, set(bad))?;
                        }
                    }
                    if matches!(key, "main" | "kind" | "command") {
                        let text = doc.with(|l| drop(l.remove(at)));
                        refused("dropped setting", None, text)?;
                    }
                }
            }
        }
        Ok(())
    });
    counts.require(
        10,
        &[
            "unknown key",
            "misplaced key",
            "repeated key",
            "unknown kind",
            "wrong type",
            "missing value",
            "blank string",
            "leading -",
            "bad header",
            "strict not allowed",
            "command not allowed",
            "bare CR",
            "cut-off line",
            "dropped setting",
        ],
    );
}

/// The config that these complete lines spell out, if they make one.
fn fold(lines: &[Line]) -> Option<Config> {
    type Fields<'a> = BTreeMap<&'a str, &'a Val>;
    fn text(fields: &Fields, key: &str) -> Option<String> {
        match fields.get(key) {
            Some(Val::Text(s)) => Some(s.clone()),
            _ => None,
        }
    }
    fn flag(fields: &Fields, key: &str) -> Option<bool> {
        match fields.get(key) {
            Some(Val::Bool(b)) => Some(*b),
            _ => None,
        }
    }
    let mut tables = vec![(0, Fields::new())];
    for (i, line) in lines.iter().enumerate() {
        match &line.effect {
            Effect::Blank => {}
            Effect::Header => tables.push((i + 1, Fields::new())),
            Effect::Set(key, val) => {
                tables.last_mut()?.1.insert(key, val);
            }
        }
    }
    let (_, root) = tables.remove(0);
    if tables.is_empty() {
        return None;
    }
    let steps = tables.into_iter().map(|(line, fields)| {
        let word = text(&fields, "kind")?;
        let kind = KINDS.iter().find(|k| k.1 == word)?.0;
        let command = text(&fields, "command");
        if kind == StepKind::Run && command.is_none() {
            return None;
        }
        Some(StepConfig {
            kind,
            name: text(&fields, "name").unwrap_or(word),
            required: flag(&fields, "required").unwrap_or(true),
            command,
            strict: flag(&fields, "strict").unwrap_or(false),
            line,
        })
    });
    Some(Config {
        main: text(&root, "main")?,
        remote: text(&root, "remote"),
        steps: steps.collect::<Option<_>>()?,
    })
}

#[test]
fn cut_file_keeps_every_complete_line() {
    let counts = Counts::default();
    check(case(), |case| {
        let (doc, model) = case.build();
        let (text, spans) = doc.render();
        prop_assert_eq!(fold(&doc.lines), Some(model), "the oracle: {:?}", text);
        for p in (0..=text.len()).filter(|&p| text.is_char_boundary(p)) {
            let cut = &text[..p];
            let got = Config::parse(cut);
            let broken = spans
                .iter()
                .position(|s| (s.core.start < p && p < s.core.end) || s.inside_crlf == Some(p));
            if let Some(i) = broken {
                counts.hit("cut inside a line");
                prop_assert!(
                    matches!(got, Err(ConfigError::Invalid { line, .. }) if line == i + 1),
                    "want an error on line {}, got {got:?}: {cut:?}",
                    i + 1
                );
                continue;
            }
            // A blank line past the cut has no effect, so it may be counted.
            let complete = spans.iter().take_while(|s| s.core.end <= p).count();
            match (fold(&doc.lines[..complete]), got) {
                (Some(want), Ok(got)) => {
                    counts.hit("parsed");
                    counts.hit_if(
                        "parsed with fewer steps",
                        got.steps.len() < case.steps.len(),
                    );
                    prop_assert_eq!(got, want, "{:?}", cut);
                }
                (None, Err(ConfigError::Invalid { .. })) => counts.hit("incomplete"),
                (want, got) => prop_assert!(false, "want {want:?}, got {got:?}: {cut:?}"),
            }
        }
        Ok(())
    });
    counts.require(
        100,
        &[
            "cut inside a line",
            "parsed",
            "parsed with fewer steps",
            "incomplete",
        ],
    );
}

#[test]
fn garbage_never_panics() {
    let garbage = || {
        let chars = select(vec![
            '"', '\'', '[', ']', '=', '#', '\\', '\r', '\n', '\0', ' ', 'n', 'é', '\u{feff}',
        ]);
        prop::collection::vec(chars, 1..40).prop_map(|c| c.into_iter().collect::<String>())
    };
    let counts = Counts::default();
    let at = any::<prop::sample::Index>;
    check((case(), garbage(), at(), at()), |(case, junk, at, cut)| {
        let boundary = |s: &str, i: prop::sample::Index| {
            let all: Vec<_> = (0..=s.len()).filter(|&p| s.is_char_boundary(p)).collect();
            *i.get(&all)
        };
        let mut text = case.build().0.text();
        text.insert_str(boundary(&text, at), &junk);
        for s in [&junk, &text, &text[..boundary(&text, cut)]] {
            match Config::parse(s) {
                Ok(_) => counts.hit("parsed"),
                Err(_) => counts.hit("refused"),
            }
        }
        Ok(())
    });
    counts.require(10, &["parsed", "refused"]);
}
