//! Check repeated `switch` cases and `match` arms (`checks/cases_ecma.rs`,
//! `cases_go.rs`, `cases_rust.rs`) against a model: both sides add, move or
//! remove cases at different places of one file. The merged text is built by
//! the model, not by the merge engine.
//!
//! In TypeScript, JavaScript and Rust a repeat counts only when the two cases
//! run different code; Go rejects any repeat.
//!
//! Not generated, because the checks compare text and do not see them: one
//! value spelled in two ways (`'a'` and `"a"`, `9` and `0x9`), a Go case in
//! parentheses, and a Rust pattern that only overlaps another (`8 | 9` and
//! `9` are generated, as different patterns).
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Lang {
    Ts,
    Tsx,
    Js,
    Go,
    Rust,
}
use Lang::*;

impl Lang {
    fn language(self) -> Language {
        match self {
            Ts => Language::TypeScript,
            Tsx => Language::Tsx,
            Js => Language::JavaScript,
            Go => Language::Go,
            Rust => Language::from_name("rust").expect("Rust is supported"),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Ts => "ts",
            Tsx => "tsx",
            Js => "js",
            Go => "go",
            Rust => "rs",
        }
    }

    /// One name for the three that share a check.
    fn family(self) -> &'static str {
        match self {
            Ts | Tsx | Js => "ecma",
            Go => "go",
            Rust => "rust",
        }
    }

    fn kinds(self) -> &'static [Kind] {
        match self {
            Ts | Tsx | Js => &[Script],
            // Those with a tag more often: only they and type switches count.
            Go => &[
                Tag,
                Tag,
                InitTag,
                TypeSwitch,
                BoundTypeSwitch,
                Tagless,
                InitTagless,
                TrueTag,
                Select,
            ],
            Rust => &[Match],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Script,
    Match,
    Tag,
    InitTag,
    TypeSwitch,
    BoundTypeSwitch,
    Tagless,
    InitTagless,
    TrueTag,
    Select,
}
use Kind::*;

/// Why a case text counts or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Literal,
    Name,
    Type,
    Pattern,
    /// Never a repeat, for this reason.
    Never(Near),
}
use Class::*;

/// How a merge without a finding comes close to one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Near {
    /// Both sides brought one case to two switches, neither inside the other.
    TwoSwitches,
    /// The same, one switch inside the other.
    Nested,
    /// One switch has the case twice, but both run the same code.
    SameBody,
    /// Base or a side already has the repeat.
    OldRepeat,
    /// Both sides brought one of these to one switch.
    Call,
    /// `a[0]`, `NaN`, `x > 1`: neither a literal nor a dotted name.
    OtherExpression,
    Tagless,
    Select,
    Guard,
    Attribute,
}

/// A case that counts: its class and canonical text.
type Key = (Class, String);

/// The spellings of one case that count as the same, and its class. The first
/// spelling is the canonical one.
type Spelled = (&'static [&'static str], Class);

const SCRIPT: &[Spelled] = &[
    (&["1", "(1)", "/* c */ 1", "((/* c */ 1))"], Literal),
    (&["1.5"], Literal),
    (&["-1", "(-1)", "- 1"], Literal),
    (&["'a b'", "('a b')"], Literal),
    (&["\"k\""], Literal),
    (&["true"], Literal),
    (&["null"], Literal),
    (&["undefined"], Literal),
    (&["Z", "(Z)"], Name),
    (&["A.B", "A . B", "(A.B)", "A./* c */B"], Name),
    (&["this.a.b"], Name),
    (&["f()"], Never(Near::Call)),
    (&["f().b"], Never(Near::Call)),
    (&["a.f(1)"], Never(Near::Call)),
    (&["a?.b"], Never(Near::OtherExpression)),
    (&["a?.b.c"], Never(Near::OtherExpression)),
    (&["a[0]"], Never(Near::OtherExpression)),
    (&["NaN"], Never(Near::OtherExpression)),
    (&["`t`"], Never(Near::OtherExpression)),
    (&["x > 1"], Never(Near::OtherExpression)),
    (&["!a"], Never(Near::OtherExpression)),
];

const GO_VALUES: &[Spelled] = &[
    (&["1", "/* c */ 1", "1 /* c */"], Literal),
    (&["1.5"], Literal),
    (&["-1"], Literal),
    (&["+2"], Literal),
    (&["\"a b\""], Literal),
    (&["`k`"], Literal),
    (&["'k'"], Literal),
    (&["Z"], Name),
    (&["pkg.Z"], Name),
    (&["a.b.c"], Name),
    (&["f()"], Never(Near::Call)),
    (&["f().z"], Never(Near::Call)),
    (&["pkg.F(1)"], Never(Near::Call)),
    (&["a[0]"], Never(Near::OtherExpression)),
    (&["x + 1"], Never(Near::OtherExpression)),
    (&["true"], Never(Near::OtherExpression)),
];

const GO_TYPES: &[Spelled] = &[
    (&["int", "/* c */ int"], Type),
    (&["error"], Type),
    (&["nil"], Type),
    (&["*T"], Type),
    (&["pkg.T"], Type),
    (&["[]int"], Type),
    (&["map[string]int"], Type),
    (&["func(int) error"], Type),
    (&["interface{}"], Type),
];

const GO_CONDITIONS: &[Spelled] = &[
    (&["ok"], Never(Near::Tagless)),
    (&["a.ok"], Never(Near::Tagless)),
    (&["x > 1"], Never(Near::Tagless)),
    (&["f()"], Never(Near::Tagless)),
];

const GO_CHANNELS: &[Spelled] = &[
    (&["<-c"], Never(Near::Select)),
    (&["v := <-c"], Never(Near::Select)),
    (&["c <- 1"], Never(Near::Select)),
    (&["<-a.c"], Never(Near::Select)),
];

const PATTERNS: &[Spelled] = &[
    (&["1"], Pattern),
    (&["-1"], Pattern),
    (&["\"a b\""], Pattern),
    (&["\"a  b\""], Pattern),
    (&["'c'"], Pattern),
    (&["true"], Pattern),
    (&["MAX"], Pattern),
    (&["E::A", "E::/* c */A"], Pattern),
    (&["a::b::C"], Pattern),
    (&["Some(1)", "Some(/* c */ 1)", "Some( 1 )"], Pattern),
    (&["1..=5"], Pattern),
    (&["2 | 3", "2\n            | 3"], Pattern),
    (&["(1, 2)"], Pattern),
    (&["P { a: 1, .. }"], Pattern),
];

impl Kind {
    fn table(self) -> &'static [Spelled] {
        match self {
            Script => SCRIPT,
            Match => PATTERNS,
            Tag | InitTag => GO_VALUES,
            TypeSwitch | BoundTypeSwitch => GO_TYPES,
            Tagless | InitTagless | TrueTag => GO_CONDITIONS,
            Select => GO_CHANNELS,
        }
    }

    /// Whether a case here can ever count.
    fn counts(self) -> bool {
        !matches!(self, Tagless | InitTagless | TrueTag | Select)
    }
}

/// One case or arm.
#[derive(Clone, Copy, Debug)]
struct Item {
    /// What it compares with: an index into the kind's table, modulo its
    /// length.
    name: usize,
    /// How it is written, and what is written beside it.
    form: usize,
    /// The value it returns; `None` for no statement at all.
    body: Option<usize>,
    /// Unique in the file, but a moved case keeps it.
    id: usize,
}

/// What one item is in its place.
struct Written {
    /// The text before the body.
    text: String,
    /// The text a Rust finding names.
    symbol: String,
    /// The canonical case, whether it counts or not.
    core: &'static str,
    /// What it repeats if another item of the place has it too.
    keys: Vec<Key>,
    /// Why it has no keys.
    never: Option<Near>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Body {
    Empty,
    Value(usize),
    /// Rust: a block around the value is other code to the check.
    Block(usize),
    /// The switch written in it.
    Switch(usize),
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Version {
    Base,
    Ours,
    Theirs,
    Merged,
}
use Version::*;

const SIDES: [Version; 2] = [Ours, Theirs];

impl Version {
    /// Whether this version has what `by` brought.
    fn has(self, by: Version) -> bool {
        by == Base || self == by || self == Merged
    }
}

/// One `switch`, `select` or `match`.
#[derive(Clone, Debug)]
struct Place {
    kind: Kind,
    /// The place it is written in, and the id of the case there.
    parent: Option<(usize, usize)>,
    /// In the same function as the place before it.
    joined: bool,
    /// Whether there is a `default`, and whether it comes first. Rust always
    /// writes it last.
    default: Option<bool>,
    base: Vec<Item>,
    /// Who added it, before which entry of `base`, and the entry. The two
    /// sides never add at the same position.
    added: Vec<(Version, usize, Item)>,
    /// Who removed it, and its index in `base`.
    removed: Vec<(Version, usize)>,
    /// Whether ours adds at even positions and theirs at odd ones.
    ours_even: bool,
}

impl Place {
    /// The cases of version `v` in order, with who brought each.
    fn items(&self, v: Version) -> Vec<(Version, Item)> {
        let mut out = Vec::new();
        for at in 0..=self.base.len() {
            let here = |(by, gap, _): &&(Version, usize, Item)| v.has(*by) && *gap == at;
            let added = self.added.iter().filter(here);
            out.extend(added.map(|(by, _, item)| (*by, *item)));
            if let Some(item) = self.base.get(at) {
                if !self.removed.iter().any(|(by, i)| v.has(*by) && *i == at) {
                    out.push((Base, *item));
                }
            }
        }
        out
    }

    fn write(&self, item: Item) -> Written {
        let Item { form, id, .. } = item;
        let table = self.kind.table();
        let (spellings, class) = table[item.name % table.len()];
        let core = spellings[0];
        let spelled = spellings[form / 10 % spellings.len()];
        let mut out = Written {
            text: spelled.into(),
            symbol: String::new(),
            core,
            keys: vec![(class, core.into())],
            never: None,
        };
        // Beside another value, which only a moved case can repeat.
        let mut list = |other: String, class: Class| {
            out.text = if form % 2 == 0 {
                format!("{other}, {spelled}")
            } else {
                format!("{spelled}, {other}")
            };
            out.keys.push((class, other));
        };
        match (self.kind, form % 10) {
            (Tag | InitTag, 0 | 1) => list(format!("{}", 1000 + id), Literal),
            (TypeSwitch | BoundTypeSwitch, 0 | 1) => list(format!("F{id}"), Type),
            (Tagless | InitTagless | TrueTag, 0 | 1) => {
                list(format!("b{id}"), Never(Near::Tagless));
            }
            // A longer pattern is another pattern.
            (Match, 0) => {
                out.text = format!("{spelled} | {}", 1000 + id);
                out.keys = vec![(class, format!("{core} | {}", 1000 + id))];
            }
            (Match, 1) => {
                out.text = format!("{spelled} if p{id}");
                out.never = Some(Near::Guard);
            }
            (Match, 2) => {
                out.text = format!("#[cfg(p{id})]\n        {spelled}");
                out.never = Some(Near::Attribute);
            }
            _ => {}
        }
        if let Never(why) = class {
            out.never = Some(why);
        }
        if out.never.is_some() {
            // Go: the value beside it still counts.
            out.keys
                .retain(|(c, _)| self.kind != Match && !matches!(c, Never(_)));
        }
        out.symbol = out.text.split_whitespace().collect::<Vec<_>>().join(" ");
        out
    }
}

/// Who brought a case, what it runs, and its [`Written::symbol`].
type Arm = (Version, Body, String);

/// A case one place has twice.
struct Repeat {
    key: Key,
    symbol: String,
    count: usize,
    same_body: bool,
    /// Who brought the first two, and what they run.
    first: (Version, Body),
    second: (Version, Body),
}

/// A finding the model wants, and what its message must contain.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Want {
    symbol: String,
    message: String,
}

#[derive(Clone, Debug)]
struct File {
    lang: Lang,
    /// Keeps the functions of two files apart.
    index: usize,
    places: Vec<Place>,
}

impl File {
    fn path(&self) -> String {
        format!("p/f{}.{}", self.index, self.lang.extension())
    }

    /// The place written in the case `id` of place `i`.
    fn child(&self, i: usize, id: usize) -> Option<usize> {
        self.places.iter().position(|p| p.parent == Some((i, id)))
    }

    fn own_body(&self, i: usize, item: Item) -> Body {
        match (self.child(i, item.id), item.body) {
            (Some(child), _) => Body::Switch(child),
            (None, None) => Body::Empty,
            (None, Some(n)) if self.lang == Rust && item.form % 3 == 0 => Body::Block(n),
            (None, Some(n)) => Body::Value(n),
        }
    }

    /// The cases of place `i` with what each runs: in a script, an empty one
    /// falls through to the next that has statements.
    fn arms(&self, v: Version, i: usize) -> Vec<(Version, Item, Body)> {
        let p = &self.places[i];
        let mut next = match p.default {
            Some(false) => Body::Default,
            _ => Body::Empty,
        };
        let mut out: Vec<_> = p
            .items(v)
            .into_iter()
            .rev()
            .map(|(by, item)| {
                let mut body = self.own_body(i, item);
                if self.lang.family() == "ecma" {
                    if body == Body::Empty {
                        body = next;
                    }
                    next = body;
                }
                (by, item, body)
            })
            .collect();
        out.reverse();
        out
    }

    /// The model: the cases one place has twice, one entry per place and case.
    fn repeats(&self, v: Version) -> Vec<Repeat> {
        let mut out = Vec::new();
        for (i, p) in self.places.iter().enumerate() {
            let mut groups: BTreeMap<Key, Vec<Arm>> =
                BTreeMap::new();
            for (by, item, body) in self.arms(v, i) {
                let written = p.write(item);
                for key in written.keys {
                    let group = groups.entry(key).or_default();
                    group.push((by, body, written.symbol.clone()));
                }
            }
            for (key, group) in groups {
                if let [first, second, ..] = &group[..] {
                    out.push(Repeat {
                        key,
                        symbol: first.2.clone(),
                        count: group.len(),
                        same_body: group.iter().all(|(_, body, _)| *body == first.1),
                        first: (first.0, first.1),
                        second: (second.0, second.1),
                    });
                }
            }
        }
        out
    }

    /// The repeats of the merged text that no input has anywhere in the file.
    fn new_repeats(&self) -> Vec<Repeat> {
        let old: BTreeSet<_> = [Base, Ours, Theirs]
            .into_iter()
            .flat_map(|v| self.repeats(v))
            .map(|r| r.key)
            .collect();
        let mut out = self.repeats(Merged);
        out.retain(|r| !old.contains(&r.key));
        out
    }

    /// How often version `v` has the arm `key` with `body` in the file.
    fn count_arm(&self, v: Version, key: &Key, body: Body) -> usize {
        let is_it = |i: usize, item: Item, b: Body| {
            b == body && self.places[i].write(item).keys.contains(key)
        };
        (0..self.places.len())
            .map(|i| {
                let arms = self.arms(v, i).into_iter();
                arms.filter(|(_, item, b)| is_it(i, *item, *b)).count()
            })
            .sum()
    }

    /// Rust: the side whose arm the finding calls dead. The side with more of
    /// an arm in the whole file counts as the one that added it; without one
    /// for both arms, the finding names no side.
    fn blamed(&self, r: &Repeat) -> Option<Version> {
        let adder = |body: Body| {
            let [ours, theirs] = SIDES.map(|side| self.count_arm(side, &r.key, body));
            match ours.cmp(&theirs) {
                Ordering::Greater => Some(Ours),
                Ordering::Less => Some(Theirs),
                Ordering::Equal => None,
            }
        };
        let (first, second) = (adder(r.first.1)?, adder(r.second.1)?);
        (first != second).then_some(second)
    }

    /// Whether a Rust finding would name the wrong side, as it can when both
    /// sides add the same two arms to several `match`es, the other way round.
    fn blames_the_wrong_side(&self) -> bool {
        let wrong = |r: &Repeat| self.blamed(r).is_some_and(|side| side != r.second.0);
        self.lang == Rust && self.new_repeats().iter().any(|r| !r.same_body && wrong(r))
    }

    /// The model: what the check must report.
    fn expected(&self) -> Vec<Want> {
        let new = self.new_repeats();
        if self.lang == Go {
            // Once per file, with the highest count.
            let mut counts: BTreeMap<Key, usize> = BTreeMap::new();
            for r in new {
                let most = counts.entry(r.key).or_default();
                *most = r.count.max(*most);
            }
            let want = |((class, symbol), n): (Key, usize)| {
                let effect = if class == Name {
                    ": only the first can match"
                } else {
                    ", which doesn't compile"
                };
                let message = format!("the case `{symbol}` {n} times in one switch{effect}");
                Want { symbol, message }
            };
            return counts.into_iter().map(want).collect();
        }
        let mut out: Vec<Want> = new
            .into_iter()
            .filter(|r| !r.same_body)
            .map(|r| {
                if self.lang != Rust {
                    let symbol = format!("case {}", r.key.1);
                    let message = format!("`{symbol}` twice with different bodies");
                    return Want { symbol, message };
                }
                let mut message = format!("the arm `{}` twice in one `match`; ", r.symbol);
                message += match self.blamed(&r) {
                    Some(Ours) => "ours' arm comes second",
                    Some(_) => "theirs' arm comes second",
                    None => "the second arm never runs",
                };
                Want {
                    symbol: r.symbol,
                    message,
                }
            })
            .collect();
        out.sort();
        if self.lang == Rust {
            // Two findings with the same text are one. A script's has lines.
            out.dedup();
        }
        out
    }

    fn inputs_are_clean(&self) -> bool {
        [Base, Ours, Theirs]
            .into_iter()
            .all(|v| self.repeats(v).is_empty())
    }

    /// Make `change`, unless it leaves a repeat in base or a side, or a
    /// finding that names the wrong side.
    fn change(&mut self, keep_repeats: bool, change: impl FnOnce(&mut File)) {
        let before = self.clone();
        change(self);
        if (!keep_repeats && !self.inputs_are_clean()) || self.blames_the_wrong_side() {
            *self = before;
        }
    }

    fn render(&self, v: Version) -> String {
        let mut s = String::from(if self.lang == Go { "package p\n" } else { "" });
        let mut open = false;
        for (i, p) in self.places.iter().enumerate() {
            if p.parent.is_some() {
                continue;
            }
            if !(open && p.joined) {
                if open {
                    s += "}\n";
                }
                let name = format!("f{}x{i}", self.index);
                s += &match self.lang {
                    Ts | Tsx | Js => format!("\nfunction {name}(x) {{\n"),
                    Go => format!("\nfunc {name}(x int) int {{\n"),
                    Rust => format!("\nfn {name}(x: u8) -> u8 {{\n"),
                };
                open = true;
            }
            s += &format!("    {}\n", self.switch(v, i));
        }
        s + "}\n"
    }

    /// Place `i`, without a line end. Its tag is its own, so no two nested
    /// ones are the same code.
    fn switch(&self, v: Version, i: usize) -> String {
        let p = &self.places[i];
        let head = match p.kind {
            Script => format!("switch (t{i})"),
            Match => format!("match t{i}"),
            Tag => format!("switch t{i}"),
            InitTag => format!("switch t{i} := g(); t{i}"),
            TypeSwitch => format!("switch t{i}.(type)"),
            BoundTypeSwitch => format!("switch v := t{i}.(type)"),
            Tagless => "switch".into(),
            InitTagless => format!("switch t{i} := g();"),
            TrueTag => "switch true".into(),
            Select => "select".into(),
        };
        let default = match self.lang {
            Rust => "        _ => other,\n",
            _ => "    default:\n        return other;\n",
        };
        let mut s = format!("{head} {{\n");
        let first = p.default == Some(true) && self.lang != Rust;
        if first {
            s += default;
        }
        for (_, item) in p.items(v) {
            s += &self.arm(v, i, item);
        }
        if p.default.is_some() && !first {
            s += default;
        }
        s + "    }"
    }

    fn arm(&self, v: Version, i: usize, item: Item) -> String {
        let text = self.places[i].write(item).text;
        let id = item.id;
        // The same code in several layouts.
        let style = item.form / 5 % 4;
        let body = self.own_body(i, item);
        if self.lang == Rust {
            let value = match body {
                Body::Switch(child) => self.switch(v, child),
                Body::Value(n) if style == 0 => format!("/* c{id} */ y{n}"),
                Body::Value(n) => format!("y{n}"),
                Body::Block(n) if style == 0 => format!("{{\n            y{n}\n        }}"),
                Body::Block(n) => format!("{{ y{n} }}"),
                Body::Empty | Body::Default => "{}".into(),
            };
            return format!("        {text} => {value},\n");
        }
        let body = match body {
            Body::Switch(child) => self.switch(v, child),
            Body::Value(n) | Body::Block(n) => match style {
                0 => format!("return y{n}; // c{id}"),
                1 => format!("{{ return y{n}; }}"),
                2 => format!("return  y{n}"),
                _ => format!("return y{n};"),
            },
            Body::Empty | Body::Default if style == 0 => format!("// c{id}"),
            Body::Empty | Body::Default => return format!("    case {text}:\n"),
        };
        format!("    case {text}:\n        {body}\n")
    }

    fn versions(&self) -> [String; 4] {
        [Base, Ours, Theirs, Merged].map(|v| self.render(v))
    }

    /// Whether one of the two places is written somewhere inside the other.
    fn nested(&self, a: usize, b: usize) -> bool {
        let inside = |mut i: usize, outer: usize| {
            while let Some((parent, _)) = self.places[i].parent {
                if parent == outer {
                    return true;
                }
                i = parent;
            }
            false
        };
        inside(a, b) || inside(b, a)
    }

    /// How a file without a finding comes close to one.
    fn near_misses(&self) -> BTreeSet<Near> {
        let mut out = BTreeSet::new();
        if !self.expected().is_empty() {
            return out;
        }
        // Not expected, so only for its equal bodies.
        let new = self.new_repeats().len();
        if new > 0 {
            out.insert(Near::SameBody);
        }
        if self.repeats(Merged).len() > new {
            out.insert(Near::OldRepeat);
        }
        let brought = |side: Version| {
            let places = self.places.iter().enumerate();
            places.flat_map(move |(i, p)| {
                let by_side = p.added.iter().filter(move |(by, _, _)| *by == side);
                by_side.map(move |(_, _, item)| (i, p.write(*item)))
            })
        };
        for (i, a) in brought(Ours) {
            for (j, b) in brought(Theirs) {
                if i == j {
                    if a.core == b.core {
                        out.extend(a.never);
                        out.extend(b.never);
                    }
                } else if a.keys.iter().any(|k| b.keys.contains(k)) {
                    out.insert(if self.nested(i, j) {
                        Near::Nested
                    } else {
                        Near::TwoSwitches
                    });
                }
            }
        }
        out
    }
}

/// Every place and position is taken modulo what it picks from.
#[derive(Clone, Debug)]
enum Op {
    Add {
        place: usize,
        gap: usize,
        item: RawItem,
    },
    Remove {
        place: usize,
        at: usize,
    },
    Move {
        place: usize,
        at: usize,
        to: usize,
        gap: usize,
    },
}

fn apply(file: &mut File, side: Version, op: &Op, id: usize, palette: &[usize]) {
    let count = file.places.len();
    let add = |file: &mut File, to: usize, gap: usize, item: Item| {
        let p = &mut file.places[to % count];
        let even = p.ours_even == (side == Ours);
        let gaps: Vec<usize> = (0..=p.base.len())
            .filter(|g| (g % 2 == 0) == even)
            .collect();
        if gaps.is_empty() {
            return false;
        }
        p.added.push((side, gaps[gap % gaps.len()], item));
        true
    };
    match *op {
        Op::Add { place, gap, item } => {
            add(file, place, gap, item.with(id, palette));
        }
        Op::Remove { place, at } | Op::Move { place, at, .. } => {
            let from = place % count;
            let p = &file.places[from];
            if p.base.is_empty() {
                return;
            }
            let at = at % p.base.len();
            let item = p.base[at];
            // A case with a switch in it stays where it is.
            if p.removed.contains(&(side, at)) || file.child(from, item.id).is_some() {
                return;
            }
            let gone = match *op {
                Op::Move { to, gap, .. } => add(file, to, gap, item),
                _ => true,
            };
            if gone {
                file.places[from].removed.push((side, at));
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RawItem {
    /// Index into the file's palette.
    name: usize,
    form: usize,
    body: Option<usize>,
}

/// How many different cases one file has, so that the sides meet.
const PALETTE: usize = 4;

impl RawItem {
    fn with(self, id: usize, palette: &[usize]) -> Item {
        Item {
            name: palette[self.name],
            form: self.form,
            body: self.body,
            id,
        }
    }
}

#[derive(Clone, Debug)]
struct RawPlace {
    kind: usize,
    /// Of the same kind as the file's first place, so cases can meet.
    like_first: bool,
    /// Which of the cases so far to write it in.
    parent: Option<usize>,
    joined: bool,
    default: Option<bool>,
    items: Vec<RawItem>,
    ours_even: bool,
}

fn raw_items() -> impl Strategy<Value = RawItem> {
    let body = prop::option::weighted(0.8, 0usize..3);
    (0..PALETTE, 0usize..120, body).prop_map(|(name, form, body)| RawItem { name, form, body })
}

fn raw_places() -> impl Strategy<Value = RawPlace> {
    (
        any::<usize>(),
        prop::bool::weighted(0.7),
        prop::option::of(any::<usize>()),
        any::<bool>(),
        any::<Option<bool>>(),
        prop::collection::vec(raw_items(), 1..5),
        any::<bool>(),
    )
        .prop_map(
            |(kind, like_first, parent, joined, default, items, ours_even)| RawPlace {
                kind,
                like_first,
                parent,
                joined,
                default,
                items,
                ours_even,
            },
        )
}

fn ops() -> impl Strategy<Value = Op> {
    let n = any::<usize>;
    prop_oneof![
        5 => (n(), n(), raw_items()).prop_map(|(place, gap, item)| Op::Add { place, gap, item }),
        1 => (n(), n()).prop_map(|(place, at)| Op::Remove { place, at }),
        2 => (n(), n(), n(), n())
            .prop_map(|(place, at, to, gap)| Op::Move { place, at, to, gap }),
    ]
}

fn files() -> impl Strategy<Value = File> {
    let every_case: Vec<usize> = (0..SCRIPT.len()).collect();
    (
        prop::sample::select(vec![Ts, Tsx, Js, Go, Go, Go, Rust, Rust]),
        Just(every_case).prop_shuffle(),
        prop::collection::vec(raw_places(), 1..4),
        prop::collection::vec(ops(), 1..7),
        prop::collection::vec(ops(), 1..7),
        prop::bool::weighted(0.15),
    )
        .prop_map(|(lang, palette, raw, ours, theirs, keep_repeats)| {
            let mut file = File {
                lang,
                index: 0,
                places: Vec::new(),
            };
            let mut next = 0;
            let mut fresh = || {
                next += 1;
                next
            };
            for r in &raw {
                let kinds = lang.kinds();
                let kind = match file.places.first() {
                    Some(first) if r.like_first => first.kind,
                    _ => kinds[r.kind % kinds.len()],
                };
                // A case holds at most one switch.
                let hosts: Vec<(usize, usize)> = (0..file.places.len())
                    .flat_map(|i| file.places[i].base.iter().map(move |item| (i, item.id)))
                    .filter(|&(i, id)| file.child(i, id).is_none())
                    .collect();
                let i = file.places.len();
                file.places.push(Place {
                    kind,
                    parent: r
                        .parent
                        .filter(|_| !hosts.is_empty())
                        .map(|at| hosts[at % hosts.len()]),
                    joined: r.joined,
                    default: r.default,
                    base: Vec::new(),
                    added: Vec::new(),
                    removed: Vec::new(),
                    ours_even: r.ours_even,
                });
                for item in &r.items {
                    let item = item.with(fresh(), &palette);
                    file.change(keep_repeats, |f| f.places[i].base.push(item));
                }
            }
            for (side, ops) in SIDES.into_iter().zip([&ours, &theirs]) {
                for op in ops {
                    let id = fresh();
                    file.change(keep_repeats, |f| apply(f, side, op, id, &palette));
                }
            }
            file
        })
}

/// The files of one merge.
fn cases() -> impl Strategy<Value = Vec<File>> {
    prop::collection::vec(files(), 1..3).prop_map(|mut files| {
        for (index, f) in files.iter_mut().enumerate() {
            f.index = index;
        }
        files
    })
}

fn duplicates(mut found: Vec<Finding>) -> Vec<Finding> {
    found.retain(|f| f.kind == FindingKind::DuplicateDefinition);
    found
}

/// The findings of one merge; `order` picks base, ours, theirs and merged.
fn check_files(files: &[(String, [String; 4])], order: [usize; 4]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, texts)| {
            let [base, ours, theirs, merged] = order.map(|v| texts[v].as_str());
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    duplicates(check_merge(&versions))
}

fn texts(files: &[File]) -> Vec<(String, [String; 4])> {
    files.iter().map(|f| (f.path(), f.versions())).collect()
}

/// Whether `found` has exactly one finding for each of `expected`.
fn matches(found: &[&Finding], expected: &[Want]) -> bool {
    let mut left = found.to_vec();
    expected.iter().all(|w| {
        let is_it = |f: &&Finding| f.symbol == w.symbol && f.message.contains(&w.message);
        let at = left.iter().position(is_it);
        at.map(|at| left.remove(at)).is_some()
    }) && left.is_empty()
}

/// The findings of the merge with ours and theirs swapped: only a message
/// that names a side changes, and with it the order.
fn swapped(mut found: Vec<Finding>) -> Vec<Finding> {
    for f in &mut found {
        f.message = match f.message.split_once("; theirs' arm") {
            Some((head, tail)) => format!("{head}; ours' arm{tail}"),
            None => f.message.replace("; ours' arm", "; theirs' arm"),
        };
    }
    found.sort();
    found
}

fn context(files: &[(String, [String; 4])]) -> String {
    let mut s = String::new();
    for (path, versions) in files {
        for (label, text) in ["base", "ours", "theirs", "merged"].iter().zip(versions) {
            s += &format!("--- {path} {label}\n{text}");
        }
    }
    s
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn repeats_the_merge_made_are_reported_once_and_others_never(files in cases()) {
        let texts = texts(&files);
        for (f, (_, versions)) in files.iter().zip(&texts) {
            // A text that doesn't parse is never checked.
            for text in versions {
                let parsed = parse_entities(f.lang.language(), text);
                prop_assert!(parsed.is_ok(), "{:?}\n{}", parsed, text);
            }
        }
        let found = check_files(&texts, [0, 1, 2, 3]);
        for (f, (path, [base, ours, theirs, merged])) in files.iter().zip(&texts) {
            let expected = f.expected();
            let here: Vec<&Finding> = found
                .iter()
                .filter(|o| o.path.as_deref() == Some(path))
                .collect();
            prop_assert!(
                matches(&here, &expected),
                "expected {:#?}\n{:#?}\n{}", expected, here, context(&texts)
            );
            // One file alone gives the same.
            let alone = duplicates(check(f.lang.language(), base, ours, theirs, merged));
            prop_assert!(
                matches(&alone.iter().collect::<Vec<_>>(), &expected),
                "expected {:#?}\n{:#?}\n{}", expected, alone, context(&texts)
            );
        }
        let paths: BTreeSet<_> = texts.iter().map(|(path, _)| Some(path.as_str())).collect();
        prop_assert!(found.iter().all(|f| paths.contains(&f.path.as_deref())), "{:#?}", found);
        let other_way = check_files(&texts, [0, 2, 1, 3]);
        prop_assert_eq!(swapped(found), other_way, "{}", context(&texts));
    }

    #[test]
    fn a_one_sided_merge_has_no_finding(files in cases()) {
        let texts = texts(&files);
        // Each side alone, and the merged text as the only change.
        for changed in [1, 2, 3] {
            for order in [[0, changed, 0, changed], [0, 0, changed, changed]] {
                let found = check_files(&texts, order);
                prop_assert!(found.is_empty(), "{:?} {:#?}\n{}", order, found, context(&texts));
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
    const CASES: usize = 2048;
    let (mut broken, mut near, mut several) = (0, 0, 0);
    // New repeats that must be reported, by what they are in.
    let mut kinds: BTreeMap<Kind, usize> = BTreeMap::new();
    let mut langs: BTreeMap<Lang, usize> = BTreeMap::new();
    let mut symbols: BTreeMap<(&str, String), usize> = BTreeMap::new();
    // By language: a repeat in a nested switch, one beside another case that
    // a version already repeats, and one that a move made.
    let mut nested: BTreeMap<&str, usize> = BTreeMap::new();
    let mut beside_old: BTreeMap<&str, usize> = BTreeMap::new();
    let mut moved: BTreeMap<&str, usize> = BTreeMap::new();
    // Reported cases of which one has no statement of its own.
    let mut fallthrough = 0;
    // Rust findings that must say whose arm is dead.
    let mut blamed = [0; 2];
    let mut nears: BTreeMap<(&str, Near), usize> = BTreeMap::new();
    for _ in 0..CASES {
        let files = strategy.new_tree(&mut runner).unwrap().current();
        let is_broken = files.iter().any(|f| !f.expected().is_empty());
        broken += usize::from(is_broken);
        near += usize::from(!is_broken && files.iter().any(|f| !f.near_misses().is_empty()));
        several += usize::from(files.len() > 1);
        for f in &files {
            let family = f.lang.family();
            for miss in f.near_misses() {
                *nears.entry((family, miss)).or_default() += 1;
            }
            let expected = f.expected();
            if expected.is_empty() {
                continue;
            }
            *langs.entry(f.lang).or_default() += 1;
            for w in &expected {
                blamed[0] += usize::from(w.message.contains("; ours'"));
                blamed[1] += usize::from(w.message.contains("; theirs'"));
            }
            if !f.inputs_are_clean() {
                *beside_old.entry(family).or_default() += 1;
            }
            let new: BTreeSet<Key> = f
                .new_repeats()
                .into_iter()
                .filter(|r| f.lang == Go || !r.same_body)
                .map(|r| r.key)
                .collect();
            for key in &new {
                *symbols.entry((family, key.1.clone())).or_default() += 1;
            }
            let (mut in_nested, mut by_move) = (false, false);
            for p in &f.places {
                let holds = |item: Item| p.write(item).keys.iter().any(|k| new.contains(k));
                let twice = |k: &Key| {
                    let items = p.items(Merged).into_iter();
                    items.filter(|(_, m)| p.write(*m).keys.contains(k)).count() > 1
                };
                if !new.iter().any(twice) {
                    continue;
                }
                *kinds.entry(p.kind).or_default() += 1;
                in_nested |= p.parent.is_some();
                let from_base = |id: usize| {
                    let mut all = f.places.iter().flat_map(|p| &p.base);
                    all.any(|b| b.id == id)
                };
                for (_, _, item) in p.added.iter().filter(|(_, _, item)| holds(*item)) {
                    by_move |= from_base(item.id);
                    fallthrough += usize::from(family == "ecma" && item.body.is_none());
                }
            }
            *nested.entry(family).or_default() += usize::from(in_nested);
            *moved.entry(family).or_default() += usize::from(by_move);
        }
    }
    eprintln!(
        "of {CASES}: broken {broken}, near misses {near}, several files {several}, \
         languages {langs:?}, kinds {kinds:?}, nested {nested:?}, moved {moved:?}, \
         beside an old repeat {beside_old:?}, fallthrough {fallthrough}, \
         blamed ours and theirs {blamed:?}, near misses {nears:?}, symbols {symbols:?}"
    );
    assert!(broken * 10 >= CASES && near * 10 >= CASES && several * 10 >= CASES);
    for lang in [Ts, Tsx, Js, Go, Rust] {
        assert!(langs.get(&lang).is_some_and(|n| *n >= 10), "{lang:?}");
        for kind in lang.kinds() {
            let n = kinds.get(kind).copied().unwrap_or(0);
            // A condition or a channel can be there twice.
            assert!(if kind.counts() { n >= 5 } else { n == 0 }, "{kind:?}: {n}");
            for (spellings, class) in kind.table() {
                let key = (lang.family(), spellings[0].to_string());
                let never = matches!(class, Never(_));
                assert!(never || symbols.contains_key(&key), "{key:?}");
            }
        }
    }
    for family in ["ecma", "go", "rust"] {
        for (what, count) in [
            ("nested", &nested),
            ("moved", &moved),
            ("beside an old repeat", &beside_old),
        ] {
            let n = count.get(family).copied().unwrap_or(0);
            assert!(n >= 3, "{what} in {family}: {n}");
        }
    }
    assert!(fallthrough >= 10 && blamed.iter().all(|n| *n >= 10));
    let every = [Near::TwoSwitches, Near::Nested, Near::OldRepeat];
    let expressions = [Near::Call, Near::OtherExpression];
    let of = |family, misses: &[Near]| -> Vec<(&str, Near)> {
        let all = every.iter().chain(misses);
        all.map(|miss| (family, *miss)).collect()
    };
    let wanted = [
        of("ecma", &[Near::SameBody]),
        of("ecma", &expressions),
        of("go", &[Near::Tagless, Near::Select]),
        of("go", &expressions),
        of("rust", &[Near::SameBody, Near::Guard, Near::Attribute]),
    ];
    for key in wanted.concat() {
        let n = nears.get(&key).copied().unwrap_or(0);
        assert!(n >= 5, "{key:?}: {n}");
    }
}
