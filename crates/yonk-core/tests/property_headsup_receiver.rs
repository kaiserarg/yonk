//! Receiver types in the heads-up scan (`headsup/scan/receiver.rs`) never
//! hide a use of the changed method: generated files in which `x.charge` is
//! called on a `Cart` (whose `charge` changes its contract), a subtype or
//! alias of it, a `Card` (an unrelated class with its own `charge`), or
//! something no reader of one file can type, scanned through the public API.
//!
//! The oracle is the shape each file is built from, never the scan. Bindings
//! are merged without scopes by design, so a `Card` that shares its name with
//! another binding may get a note ([`Expect::Either`]). Not generated, as the
//! scan can't see them: interfaces and protocols `Cart` satisfies without
//! naming them, a TypeScript default import under another name,
//! `x["charge"]`, user classes named like a builtin (`List`, `Map`), a mixin's
//! own `this`/`self` when only a sibling base is a `Cart`, and a class whose
//! base is a parameter (`(Base) => class A extends Base {}`).
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::headsup::scan::{scan, scan_incoming, ScanOptions};

const NOW: u64 = 1_000;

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

// ---- A scratch repo. ----

/// A repo on `main` and one worktree per agent, removed on drop.
struct Repo {
    root: PathBuf,
    /// Worktree 0 is the sender.
    wts: Vec<PathBuf>,
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false", "-c", "gc.auto=0"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {err}");
}

fn write(dir: &Path, path: &str, text: impl AsRef<[u8]>) {
    let full = dir.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, text).unwrap();
}

fn commit(dir: &Path) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "c"]);
}

impl Repo {
    fn new<T: AsRef<[u8]>>(base: &[(String, T)], agents: usize) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("yonk-prop-headsup-{}-{n}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(&root).unwrap();
        let mut repo = Repo {
            root: root.canonicalize().unwrap(),
            wts: Vec::new(),
        };
        let main = repo.root.join("main");
        fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        for (path, text) in base {
            write(&main, path, text);
        }
        commit(&main);
        for i in 0..agents {
            let wt = repo.root.join(format!("w{i}"));
            let branch = format!("agent/w{i}");
            let at = wt.to_str().unwrap();
            git(&main, &["worktree", "add", "-q", "-b", &branch, at]);
            repo.wts.push(wt);
        }
        repo
    }

    /// A worktree's agent id when it has no other name: its path.
    fn agent(&self, i: usize) -> String {
        self.wts[i].display().to_string()
    }

    fn opts(&self, i: usize) -> ScanOptions {
        ScanOptions {
            repo: self.wts[i].clone(),
            agent: self.agent(i),
            now: NOW,
            default_branch: None,
        }
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<String, usize>>);

impl Counts {
    fn hit(&self, name: impl Into<String>) {
        *self.0.borrow_mut().entry(name.into()).or_default() += 1;
    }

    /// Every count reaches its floor.
    fn at_least(&self, floors: &[(&str, usize)]) {
        let counts = self.0.borrow();
        for (name, floor) in floors {
            let n = counts.get(*name).copied().unwrap_or(0);
            assert!(n >= *floor, "{name}: {n} < {floor} in {counts:#?}");
        }
    }
}

// ---- The languages and their base commit. ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Lang {
    Ts,
    Py,
    Go,
    Rust,
    Java,
}
use Lang::{Go, Java, Py, Rust, Ts};

impl Lang {
    /// The path of the changed class, and its text on `main`.
    fn cart(self) -> (&'static str, &'static str) {
        match self {
            Ts => ("src/cart.ts", "export class Cart {\n  charge(n: number) { return n; }\n}\n"),
            Py => ("app/cart.py", "class Cart:\n    def charge(self, n):\n        return n\n"),
            Go => (
                "billing/cart.go",
                "package billing\n\ntype Cart struct{}\n\nfunc (c *Cart) Charge(n int) int { return n }\n",
            ),
            Rust => (
                "src/cart.rs",
                "pub struct Cart;\n\nimpl Cart {\n    pub fn charge(&self, n: u32) -> u32 { n }\n}\n",
            ),
            Java => (
                "app/Cart.java",
                "package app;\n\npublic class Cart {\n    public int charge(int n) { return n; }\n}\n",
            ),
        }
    }

    /// The changed class with one more parameter on `charge`.
    fn changed(self) -> String {
        let (from, to) = match self {
            Ts => ("n: number", "n: number, to: string"),
            Py => ("self, n", "self, n, to"),
            Go => ("n int", "n int, to string"),
            Rust => ("n: u32", "n: u32, to: u32"),
            Java => ("int n", "int n, int to"),
        };
        self.cart().1.replace(from, to)
    }

    /// `main`: `Cart`, the unrelated `Card`, `Gold` < `Premium` < `Cart`,
    /// and other names for both classes in a file of their own.
    fn base(self) -> Vec<(String, String)> {
        let (path, cart) = self.cart();
        let more: &[(&str, &str)] = match self {
            Ts => &[
                ("src/card.ts", "export class Card {\n  charge(n: number) { return n; }\n}\n"),
                ("src/premium.ts", "import { Cart } from './cart';\nexport class Premium extends Cart {}\n"),
                ("src/gold.ts", "import { Premium } from './premium';\nexport class Gold extends Premium {}\n"),
                (
                    "src/alias.ts",
                    "import { Cart } from './cart';\nimport { Card } from './card';\nexport { Cart as Basket } from './cart';\nexport { Card as Purse } from './card';\nexport const Trolley = Cart;\nexport const Wagon = class extends Cart {};\nexport const Wallet = Card;\n",
                ),
            ],
            Py => &[
                ("app/__init__.py", ""),
                ("app/card.py", "class Card:\n    def charge(self, n):\n        return n\n"),
                ("app/premium.py", "from app.cart import Cart\n\n\nclass Premium(Cart):\n    pass\n"),
                ("app/gold.py", "from app.premium import Premium\n\n\nclass Gold(Premium):\n    pass\n"),
                (
                    "app/alias.py",
                    "from app.cart import Cart\nfrom app.cart import Cart as Basket\nfrom app.card import Card\nfrom app.card import Card as Purse\n\nTrolley = Cart\ntype Wagon = Cart\nWallet = Card\n",
                ),
            ],
            Go => &[
                ("go.mod", "module example.com/m\n\ngo 1.22\n"),
                (
                    "billing/card.go",
                    "package billing\n\ntype Card struct{}\n\nfunc (c *Card) Charge(n int) int { return n }\n",
                ),
                ("billing/premium.go", "package billing\n\ntype Premium struct {\n\tCart\n}\n"),
                ("billing/gold.go", "package billing\n\ntype Gold struct {\n\tn int\n\t*Premium\n}\n"),
                ("billing/alias.go", "package billing\n\ntype Basket = Cart\n\ntype Purse = Card\n"),
            ],
            Rust => &[("src/card.rs", "pub struct Card;\n\nimpl Card {\n    pub fn charge(&self, n: u32) -> u32 { n }\n}\n")],
            Java => &[(
                "app/Card.java",
                "package app;\n\npublic class Card {\n    public int charge(int n) { return n; }\n}\n",
            )],
        };
        let mut files = vec![(path.to_string(), cart.to_string())];
        files.extend(more.iter().map(|(p, t)| (p.to_string(), t.to_string())));
        files
    }

    /// The path of the `i`th generated file (Go: in its own package).
    fn use_path(self, i: usize) -> String {
        match self {
            Ts => format!("src/use{i}.ts"),
            Py => format!("app/use{i}.py"),
            Go => format!("use{i}/use.go"),
            Rust => format!("src/use{i}.rs"),
            Java => format!("app/Use{i}.java"),
        }
    }

    /// What every generated file starts with. All see `Cart`: without that
    /// no member of it is looked for. `Al@f` and `Bl@f` are this file's own
    /// names for `Cart` and `Card`.
    fn header(self) -> &'static str {
        match self {
            Ts => "import { Cart, Cart as Al@f } from './cart';\nimport { Card, Card as Bl@f } from './card';\nimport * as ns from './cart';\nimport * as other from './card';\nimport { Premium } from './premium';\nimport { Gold } from './gold';\nimport { Basket, Purse, Trolley, Wagon, Wallet } from './alias';\n\n",
            Py => "import typing\nfrom typing import Any, Optional\nimport app.cart as ns\nimport app.card as other\nfrom app.cart import Cart, Cart as Al@f\nfrom app.card import Card, Card as Bl@f\nfrom app.premium import Premium\nfrom app.gold import Gold\nfrom app.alias import Basket, Purse, Trolley, Wagon, Wallet\n\n\n",
            Go => "package use\n\nimport \"example.com/m/billing\"\n\ntype Al@f = billing.Cart\n\ntype En@f struct{ billing.Gold }\n\n",
            Rust => "use crate::card::Card;\nuse crate::cart::Cart;\n\n",
            Java => "package app;\n\n",
        }
    }
}

// ---- The shapes. ----
//
// In a template `@f` is the file's unique function or class name, `@c` the
// receiver's name and `@T` its type. A template whose text declares
// `class @f` or a method on `@f` makes the call in that class's `go`.

/// What the scan must say about one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    Note,
    NoNote,
    /// Not the changed method, but the reader may not be sure of it.
    Either,
}
use Expect::{Either, NoNote, Note};

/// `(source of the type, template)`: with `Card` for `@T` there is no note.
type Source = (&'static str, &'static str);

/// Everything one language's files are generated from.
struct Shapes {
    sources: &'static [Source],
    /// Sources that lose track of the type: with `Card`, either is right.
    vague: &'static [&'static str],
    /// `(how it relates to Cart, @T)`.
    targets: &'static [(&'static str, &'static str)],
    unknown: &'static [&'static str],
    /// Code with a `@c` of type `Card` around `@I`, where another `@c` is
    /// bound (or this one re-assigned) and used.
    outer: &'static [&'static str],
    inner: &'static [&'static str],
}

const TS: Shapes = Shapes {
    sources: &[
        ("param", "export function @f(@c: @T) { return @c.charge(1); }"),
        ("param", "export function @f(@c?: @T) { return @c!.charge(1); }"),
        ("param", "export function @f(@c: @T | null) { return (@c)?.charge(1); }"),
        ("param", "export function @f(@c: Readonly<@T>) { return @c.charge(1); }"),
        ("param", "export const @f = (@c: @T) => @c.charge(1);"),
        ("annotation", "export function @f() { const @c: @T = make(); return @c.charge(1); }"),
        ("annotation", "let @c: @T;\nexport function @f() { return @c.charge(1); }"),
        ("annotation", "export function @f() { const @c = make() as @T; return @c.charge(1); }"),
        ("constructor", "export function @f() { const @c = new @T(); return @c.charge(1); }"),
        ("constructor", "export function @f() { return new @T().charge(1); }"),
        ("assignment", "export function @f() { let @c = new @T(); @c = new @T(); return @c.charge(1); }"),
        ("field", "export class @f { @c: @T; go() { return this.@c.charge(1); } }"),
        ("field", "export class @f { #@c: @T; go() { return this.#@c.charge(1); } }"),
        ("field", "export class @f { constructor(private readonly @c: @T) {} go() { return this.@c.charge(1); } }"),
        ("field", "export class @f { @c = new @T(); go() { return this.@c.charge(1); } }"),
        ("subclass", "export class @f extends @T { go() { return this.charge(1); } }"),
        ("subclass", "export class @f extends @T { go() { return [1].map((n) => this.charge(n)); } }"),
        ("subclass", "interface I@f extends @T {}\nexport function @f(@c: I@f) { return @c.charge(1); }"),
        ("subclass", "const K@f = class extends @T {};\nexport function @f(@c: K@f) { return @c.charge(1); }"),
    ],
    vague: &[
        "type K@f = @T;\nexport function @f(@c: K@f) { return @c.charge(1); }",
        "const K@f = @T;\nexport function @f() { const @c = new K@f(); return @c.charge(1); }",
        "const K@f = @T;\nexport function @f() { return new K@f().charge(1); }",
        "export function @f(@c: Partial<@T> & { n: 1 }) { return @c.charge(1); }",
        "export function @f(@c: InstanceType<typeof @T>) { return @c.charge(1); }",
        "export class @f { K = @T; go() { return new this.K().charge(1); } }",
        "export function @f(@c: Card) { @c = new @T(); return @c.charge(1); }",
        "export class @f { @c: Card; set() { this.@c = new @T(); } go() { return this.@c.charge(1); } }",
        "import K@f = ns.Cart;\nexport function @f() { return new K@f().charge(1); }",
    ],
    targets: &[
        ("exact", "Cart"),
        ("exact", "ns.Cart"),
        ("subtype", "Premium"),
        ("subtype", "Gold"),
        ("alias", "Al@f"),
        ("alias", "Basket"),
        ("alias", "Trolley"),
        ("alias", "Wagon"),
        ("other", "Card"),
        ("other", "Card"),
        ("other", "other.Card"),
        ("other", "Bl@f"),
        ("other", "Purse"),
        ("other", "Wallet"),
    ],
    unknown: &[
        "export function @f(@c) { return @c.charge(1); }",
        "export function @f(@c: any) { return @c.charge(1); }",
        "export function @f(@c: Card | Cart) { return @c.charge(1); }",
        "export function @f<T>(@c: T) { return @c.charge(1); }",
        "export function @f() { const @c = make(); return @c.charge(1); }",
        "export function @f(xs: Card[]) { for (const @c of xs) { @c.charge(1); } }",
        "export function @f(xs) { const { @c } = xs; return @c.charge(1); }",
        "export function @f(xs) { const [, @c] = xs; return @c.charge(1); }",
        "export function @f({ @c }) { return @c.charge(1); }",
        "export function @f(w) { return w.@c.charge(1); }",
        "export function @f() { return @c.charge(1); }",
        "export const @f = function () { return this.charge(1); };",
        "export class @f { @c; go() { return this.@c.charge(1); } }",
        "export function @f(Cls) { return new Cls().charge(1); }",
        "export function @f(Card) { const @c = new Card(); return @c.charge(1); }",
        "export function @f(w) { return new w.Card().charge(1); }",
        "export function @f(xs) { for (const Cls of xs) { new Cls().charge(1); } }",
        "const { Cart: K@f } = require('./cart');\nexport function @f() { return new K@f().charge(1); }",
        "const K@f = require('./cart');\nexport function @f() { return new K@f().charge(1); }",
    ],
    outer: &[
        "export function @f(@c: Card, xs: any) { @I }",
        "let @c = new Card();\nexport function @f(xs: any) { @I }",
        "let @c: Card = make();\nexport const @f = (xs: any) => { @I };",
    ],
    inner: &[
        "xs.map((@c) => @c.charge(1));",
        "xs.map(@c => @c.charge(1));",
        "xs.map(function (@c) { return @c.charge(1); });",
        "xs.map((@c: Cart) => @c.charge(1));",
        "xs.map(({ @c }) => @c.charge(1));",
        "xs.map((...@c) => @c.charge(1));",
        "for (const @c of xs) { @c.charge(1); }",
        "for (@c of xs) { @c.charge(1); }",
        "try { xs(); } catch (@c) { @c.charge(1); }",
        "{ const { @c } = xs; @c.charge(1); }",
        "{ const { a: @c } = xs; @c.charge(1); }",
        "{ const { @c = 1 } = xs; @c.charge(1); }",
        "{ const [@c] = xs; @c.charge(1); }",
        "{ const @c = new Cart(); @c.charge(1); }",
        "{ const @c: Premium = xs; @c.charge(1); }",
        "{ let @c; @c = xs; @c.charge(1); }",
        "@c = make(); @c.charge(1);",
        "@c = new Cart(); @c.charge(1);",
        "@c ??= xs; @c.charge(1);",
        "({ @c } = xs); @c.charge(1);",
        "[@c] = xs; @c.charge(1);",
    ],
};

const PY: Shapes = Shapes {
    sources: &[
        ("param", "def @f(@c: @T):\n    return @c.charge(1)"),
        ("param", "def @f(@c: @T = None):\n    return @c.charge(1)"),
        ("param", "def @f(*, @c: @T | None):\n    return (@c).charge(1)"),
        ("annotation", "def @f():\n    @c: @T = make()\n    return @c.charge(1)"),
        ("annotation", "@c: @T\n\n\ndef @f():\n    return @c.charge(1)"),
        ("constructor", "def @f():\n    @c = @T()\n    return @c.charge(1)"),
        ("constructor", "def @f():\n    return @T().charge(1)"),
        ("constructor", "def @f():\n    if (@c := @T()):\n        return @c.charge(1)"),
        ("assignment", "def @f():\n    @c = @T()\n    @c = @T()\n    return @c.charge(1)"),
        ("subclass", "class @f(@T):\n    def go(self):\n        return self.charge(1)"),
        ("subclass", "class @f(@T):\n    @classmethod\n    def go(cls):\n        return cls.charge(1)"),
        ("subclass", "class @f(@T):\n    def go(self):\n        return [self.charge(n) for n in (1, 2)]"),
        ("subclass", "class K@f(@T):\n    pass\n\n\ndef @f():\n    @c = K@f()\n    return @c.charge(1)"),
    ],
    vague: &[
        "K@f = @T\n\n\ndef @f(@c: K@f):\n    return @c.charge(1)",
        "K@f = @T\n\n\ndef @f():\n    return K@f().charge(1)",
        "type K@f = @T\n\n\ndef @f(@c: K@f):\n    return @c.charge(1)",
        "def @f(@c: Optional[@T]):\n    return @c.charge(1)",
        "def @f(@c: \"@T\"):\n    return @c.charge(1)",
        "def @f(@c: Card):\n    @c = @T()\n    return @c.charge(1)",
        "class @f:\n    def __init__(self):\n        self.@c = @T()\n\n    def go(self):\n        return self.@c.charge(1)",
        "class @f:\n    @c: @T\n\n    def go(self):\n        return self.@c.charge(1)",
        "class @f:\n    Kind = @T\n\n    def go(self):\n        return self.Kind().charge(1)",
        "class @f:\n    def go(self):\n        self = @T()\n        return self.charge(1)",
    ],
    targets: &[
        ("exact", "Cart"),
        ("exact", "ns.Cart"),
        ("subtype", "Premium"),
        ("subtype", "Gold"),
        ("alias", "Al@f"),
        ("alias", "Basket"),
        ("alias", "Trolley"),
        ("alias", "Wagon"),
        ("other", "Card"),
        ("other", "Card"),
        ("other", "other.Card"),
        ("other", "Bl@f"),
        ("other", "Purse"),
        ("other", "Wallet"),
    ],
    unknown: &[
        "def @f(@c):\n    return @c.charge(1)",
        "def @f(@c=None):\n    return @c.charge(1)",
        "def @f(*@c):\n    return @c.charge(1)",
        "def @f(@c: Any):\n    return @c.charge(1)",
        "def @f(@c: typing.Any):\n    return @c.charge(1)",
        "def @f(@c: Card | Cart):\n    return @c.charge(1)",
        "def @f[T](@c: T):\n    return @c.charge(1)",
        "T@f = typing.TypeVar(\"T@f\")\n\n\ndef @f(@c: T@f):\n    return @c.charge(1)",
        "def @f():\n    @c = make()\n    return @c.charge(1)",
        "def @f(xs: list[Card]):\n    for @c in xs:\n        @c.charge(1)",
        "def @f(xs):\n    return [@c.charge(1) for @c in xs]",
        "def @f(xs):\n    _, @c = xs\n    return @c.charge(1)",
        "def @f(w):\n    return w.@c.charge(1)",
        "def @f():\n    return @c.charge(1)",
        "def @f(self):\n    return self.charge(1)",
        "def @f(Cls):\n    return Cls().charge(1)",
        "def @f(Card):\n    @c = Card()\n    return @c.charge(1)",
        "def @f(w):\n    return w.Card().charge(1)",
        "def @f(xs):\n    for Cls in xs:\n        Cls().charge(1)",
        "class K@f:\n    pass\n\n\ndef @f(K@f):\n    return K@f().charge(1)",
        "class @f:\n    def go(self, xs):\n        return map(lambda self: self.charge(1), xs)",
        "class @f:\n    def go(self, xs):\n        for self in xs:\n            self.charge(1)",
        "class @f:\n    def go(self, @c: typing.Self):\n        return @c.charge(1)",
    ],
    outer: &[
        "def @f(@c: Card, xs):\n    @I",
        "@c = Card()\n\n\ndef @f(xs):\n    @I",
        "@c: Card = make()\n\n\ndef @f(xs):\n    @I",
    ],
    inner: &[
        "return map(lambda @c: @c.charge(1), xs)",
        "return map(lambda *@c: @c.charge(1), xs)",
        "return [@c.charge(1) for @c in xs]",
        "return {k: @c.charge(1) for k, @c in xs}",
        "for @c in xs:\n        @c.charge(1)",
        "for _, (@c, _) in xs:\n        @c.charge(1)",
        "with xs as @c:\n        @c.charge(1)",
        "with xs as (_, @c):\n        @c.charge(1)",
        "try:\n        xs()\n    except ValueError as @c:\n        @c.charge(1)",
        "@c, _ = xs\n    @c.charge(1)",
        "[_, *@c] = xs\n    @c.charge(1)",
        "if (@c := make()):\n        @c.charge(1)",
        "if (@c := Cart()):\n        @c.charge(1)",
        "@c = make()\n    @c.charge(1)",
        "@c = Cart()\n    @c.charge(1)",
        "@c: Premium = xs\n    @c.charge(1)",
        "@c += xs\n    @c.charge(1)",
        "def g(@c):\n        return @c.charge(1)\n    return g",
        "def g(@c: Cart):\n        return @c.charge(1)\n    return g",
        "def g(@c=1):\n        return @c.charge(1)\n    return g",
        "match xs:\n        case [@c]:\n            @c.charge(1)",
        "match xs:\n        case Cart() as @c:\n            @c.charge(1)",
        "match xs:\n        case {\"a\": @c}:\n            @c.charge(1)",
        "match xs:\n        case @c:\n            @c.charge(1)",
    ],
};

const GO: Shapes = Shapes {
    sources: &[
        ("param", "func @f(@c @T) int { return @c.Charge(1) }"),
        (
            "param",
            "func @f(n int, @c *@T) int { return (@c).Charge(n) }",
        ),
        ("param", "var @f = func(@c *@T) int { return @c.Charge(1) }"),
        (
            "annotation",
            "func @f() int {\n\tvar @c *@T = mk()\n\treturn @c.Charge(1)\n}",
        ),
        (
            "annotation",
            "var @c @T\n\nfunc @f() int { return @c.Charge(1) }",
        ),
        (
            "constructor",
            "func @f() int {\n\t@c := @T{}\n\treturn @c.Charge(1)\n}",
        ),
        (
            "constructor",
            "func @f() int {\n\t@c, n := &@T{}, 1\n\treturn @c.Charge(n)\n}",
        ),
        (
            "constructor",
            "func @f() int {\n\tvar @c = new(@T)\n\treturn @c.Charge(1)\n}",
        ),
        ("constructor", "func @f() int { return (&@T{}).Charge(1) }"),
        (
            "assignment",
            "func @f() int {\n\t@c := new(@T)\n\t@c = &@T{}\n\treturn @c.Charge(1)\n}",
        ),
        (
            "subclass",
            "type @f struct{ @T }\n\nfunc (@c *@f) Go() int { return @c.Charge(1) }",
        ),
        (
            "subclass",
            "type @f struct {\n\tn int\n\t*@T\n}\n\nfunc (@c @f) Go() int { return @c.Charge(1) }",
        ),
        (
            "subclass",
            "type K@f[U any] struct{ @T }\n\nfunc @f(@c *K@f[int]) int { return @c.Charge(1) }",
        ),
    ],
    vague: &[
        "type K@f = @T\n\nfunc @f(@c *K@f) int { return @c.Charge(1) }",
        "type K@f struct{ @c *@T }\n\nfunc @f(w K@f) int { return w.@c.Charge(1) }",
        "func @f(x any) int { return x.(*@T).Charge(1) }",
        "func @f(x any) int {\n\t@c := x.(*@T)\n\treturn @c.Charge(1)\n}",
        "func @f(xs []*@T) int { return xs[0].Charge(1) }",
    ],
    targets: &[
        ("exact", "billing.Cart"),
        ("subtype", "billing.Premium"),
        ("subtype", "billing.Gold"),
        ("subtype", "En@f"),
        ("alias", "billing.Basket"),
        ("alias", "Al@f"),
        ("other", "billing.Card"),
        ("other", "billing.Card"),
        ("other", "billing.Purse"),
    ],
    unknown: &[
        "func @f() int {\n\t@c := mk()\n\treturn @c.Charge(1)\n}",
        "func @f() int {\n\t@c, err := mk()\n\t_ = err\n\treturn @c.Charge(1)\n}",
        "func @f() int {\n\tvar @c, err = mk()\n\t_ = err\n\treturn @c.Charge(1)\n}",
        "func @f(xs []billing.Card) {\n\tfor _, @c := range xs {\n\t\t@c.Charge(1)\n\t}\n}",
        "func @f[T any](@c T) int { return @c.Charge(1) }",
        "type K@f[T any] struct{}\n\nfunc (k *K@f[U]) @f(@c U) int { return @c.Charge(1) }",
        "type K@f[T, V any] struct{}\n\nfunc (k K@f[_, U]) @f(@c *U) int { return @c.Charge(1) }",
        "func @f(w *W) int { return w.@c.Charge(1) }",
        "func @f() int { return @c.Charge(1) }",
        "func @f() int { return mk().Charge(1) }",
        "func @f(@c interface{ Charge(int) int }) int { return @c.Charge(1) }",
        "func @f(@c ...billing.Cart) int { return @c.Charge(1) }",
    ],
    outer: &[
        "func @f(@c *billing.Card, xs any) {\n\t@I\n}",
        "var @c billing.Card\n\nfunc @f(xs any) {\n\t@I\n}",
        "var @c = &billing.Card{}\n\nfunc @f(xs any) {\n\t@I\n}",
    ],
    inner: &[
        "for _, @c := range xs {\n\t\t@c.Charge(1)\n\t}",
        "for _, @c = range xs {\n\t\t@c.Charge(1)\n\t}",
        "if @c := mk(); true {\n\t\t@c.Charge(1)\n\t}",
        "if @c, ok := xs.(*billing.Cart); ok {\n\t\t@c.Charge(1)\n\t}",
        "{\n\t\t@c := &billing.Cart{}\n\t\t@c.Charge(1)\n\t}",
        "{\n\t\tvar @c billing.Premium\n\t\t@c.Charge(1)\n\t}",
        "{\n\t\tvar @c = mk()\n\t\t@c.Charge(1)\n\t}",
        "switch @c := xs.(type) {\n\tcase *billing.Cart:\n\t\t@c.Charge(1)\n\t}",
        "select {\n\tcase @c := <-xs:\n\t\t@c.Charge(1)\n\t}",
        "select {\n\tcase @c, ok := <-xs:\n\t\t@c.Charge(1)\n\t}",
        "func(@c *billing.Cart) { @c.Charge(1) }(nil)",
        "@c = mk()\n\t@c.Charge(1)",
        "@c = new(billing.Cart)\n\t@c.Charge(1)",
        "@c, _ = mk()\n\t@c.Charge(1)",
    ],
};

/// Rust and Java: the same sources, none of which the scan reads.
const RUST: Shapes = Shapes {
    sources: &[
        ("param", "pub fn @f(@c: &@T) -> u32 { @c.charge(1) }"),
        (
            "annotation",
            "pub fn @f() -> u32 { let @c: @T = make(); @c.charge(1) }",
        ),
        (
            "constructor",
            "pub fn @f() -> u32 { let @c = @T; @c.charge(1) }",
        ),
        (
            "assignment",
            "pub fn @f() -> u32 { let mut @c = make(); @c = @T; @c.charge(1) }",
        ),
        (
            "field",
            "pub struct @f { @c: @T }\n\nimpl @f { fn go(&self) -> u32 { self.@c.charge(1) } }",
        ),
    ],
    vague: &["type K@f = @T;\n\npub fn @f(@c: K@f) -> u32 { @c.charge(1) }"],
    targets: &[("exact", "Cart"), ("other", "Card")],
    unknown: &["pub fn @f<T: Pay>(@c: T) -> u32 { @c.charge(1) }"],
    outer: &["pub fn @f(@c: Card, xs: Vec<Cart>) { @I }"],
    inner: &[
        "for @c in xs { @c.charge(1); }",
        "let @c = Cart; @c.charge(1);",
    ],
};

const JAVA: Shapes = Shapes {
    sources: &[
        (
            "param",
            "class @f { int go(@T @c) { return @c.charge(1); } }",
        ),
        (
            "annotation",
            "class @f { int go() { @T @c = make(); return @c.charge(1); } }",
        ),
        (
            "constructor",
            "class @f { int go() { var @c = new @T(); return @c.charge(1); } }",
        ),
        (
            "assignment",
            "class @f { int go() { @T @c; @c = new @T(); return @c.charge(1); } }",
        ),
        (
            "field",
            "class @f { @T @c; int go() { return this.@c.charge(1); } }",
        ),
        (
            "subclass",
            "class @f extends @T { int go() { return charge(1) + this.charge(2); } }",
        ),
    ],
    vague: &["class @f { int go(Object x) { return ((@T) x).charge(1); } }"],
    targets: &[("exact", "Cart"), ("other", "Card")],
    unknown: &["class @f<U extends Cart> { int go(U @c) { return @c.charge(1); } }"],
    outer: &["class @f { Card @c; void go(java.util.List<Cart> xs) { @I } }"],
    inner: &[
        "for (var @c : xs) { @c.charge(1); }",
        "xs.forEach(@c -> @c.charge(1));",
    ],
};

fn shapes(lang: Lang) -> &'static Shapes {
    match lang {
        Ts => &TS,
        Py => &PY,
        Go => &GO,
        Rust => &RUST,
        Java => &JAVA,
    }
}

/// One generated file's receiver, before it has a name.
#[derive(Debug, Clone)]
struct Use {
    /// What to count it as.
    tag: String,
    template: String,
    receiver: &'static str,
    /// Another function above the call, which binds none of its names.
    pad: bool,
    expect: Expect,
}

impl Use {
    /// The text of the `i`th file of `lang`, and the entity that calls.
    fn render(&self, lang: Lang, i: usize) -> (String, String) {
        let name = format!("Pay{i}");
        let pad = match lang {
            _ if !self.pad => "",
            Ts => "export function pad(n: number) { return n; }\n\n",
            Py => "def pad(n):\n    return n\n\n\n",
            Go => "func pad(n int) int { return n }\n\n",
            Rust => "pub fn pad(n: u32) -> u32 { n }\n\n",
            Java => "class Pad {}\n\n",
        };
        let text = [lang.header(), pad, &self.template, "\n"].concat();
        let method = ["class @f", "type @f struct"]
            .iter()
            .any(|d| self.template.contains(d));
        let entity = if method && lang == Go {
            format!("{name}.Go") // `go` is a keyword
        } else if method {
            format!("{name}.go")
        } else if self.template.contains("(k ") {
            format!("K{name}.{name}") // a method of the generic type
        } else {
            name.clone()
        };
        let text = text.replace("@f", &name).replace("@c", self.receiver);
        (text, format!("{}::{entity}", lang.use_path(i)))
    }
}

fn a_use(lang: Lang) -> impl Strategy<Value = Use> {
    let s = shapes(lang);
    let shape = prop_oneof![
        6 => (select(s.sources), select(s.targets)).prop_map(|((source, text), (rel, ty))| {
            let expect = if rel == "other" { NoNote } else { Note };
            let tag = if rel == "other" { format!("no note: {source}") } else { rel.into() };
            (tag, text.replace("@T", ty), expect)
        }),
        3 => (select(s.vague), select(s.targets)).prop_map(|(text, (rel, ty))| {
            // An import alias that names `Cart` itself has no `@T`.
            let expect = if rel == "other" && text.contains("@T") { Either } else { Note };
            (format!("vague {rel}"), text.replace("@T", ty), expect)
        }),
        3 => select(s.unknown).prop_map(|text| ("unknown".into(), text.into(), Note)),
        3 => (select(s.outer), select(s.inner))
            .prop_map(|(o, i)| ("shadowed".into(), o.replace("@I", i), Note)),
    ];
    let receiver = select(vec!["c", "cart", "card", "item", "_x1"]);
    (shape, receiver, any::<bool>()).prop_map(|((tag, template, expect), receiver, pad)| Use {
        tag,
        template,
        receiver,
        pad,
        expect,
    })
}

// ---- The properties. ----

/// A repo in which worktree 0 has changed `Cart.charge`; worktree 1 is the
/// user's. Building one is the slow part, so each test keeps one a language.
fn changed_repo(lang: Lang) -> Repo {
    let repo = Repo::new(&lang.base(), 2);
    write(&repo.wts[0], lang.cart().0, lang.changed());
    repo
}

/// The using entities that get a note when worktree 1 holds `files`, which
/// are removed again.
fn noted(repo: &Repo, files: &[(String, String)]) -> Result<BTreeSet<String>, TestCaseError> {
    for (path, text) in files {
        write(&repo.wts[1], path, text);
    }
    let report = scan(&repo.opts(0));
    for (path, _) in files {
        fs::remove_file(repo.wts[1].join(path)).unwrap();
    }
    let report = report.map_err(|e| TestCaseError::fail(e.to_string()))?;
    prop_assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    prop_assert_eq!(report.changes.len(), 1);
    let to = repo.agent(1);
    prop_assert!(report.notes.iter().all(|n| n.to_agent == to));
    Ok(report.notes.into_iter().map(|n| n.target.entity).collect())
}

fn check_receivers(lang: Lang, floors: &[(&str, usize)]) {
    let counts = Counts::default();
    let repo = changed_repo(lang);
    TestRunner::new(config())
        .run(&prop::collection::vec(a_use(lang), 3..=6), |uses| {
            let mut files = Vec::new();
            let mut entities = Vec::new();
            for (i, u) in uses.iter().enumerate() {
                let (text, entity) = u.render(lang, i);
                files.push((lang.use_path(i), text));
                entities.push(entity);
            }
            let got = noted(&repo, &files)?;
            for ((u, entity), (_, text)) in uses.iter().zip(&entities).zip(&files) {
                let want = match u.expect {
                    Either => continue,
                    e => e == Note,
                };
                prop_assert_eq!(got.contains(entity), want, "{} in\n{}", entity, text);
                counts.hit(u.tag.clone());
            }
            prop_assert!(got.iter().all(|e| entities.contains(e)), "{:?}", got);
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(floors);
}

#[test]
fn receivers_ts() {
    check_receivers(
        Ts,
        &[
            ("exact", 30),
            ("subtype", 25),
            ("alias", 75),
            ("unknown", 110),
            ("shadowed", 115),
            ("vague alias", 35),
            ("vague exact", 17),
            ("vague subtype", 20),
            ("no note: param", 30),
            ("no note: annotation", 13),
            ("no note: constructor", 12),
            ("no note: assignment", 4),
            ("no note: field", 24),
            ("no note: subclass", 19),
        ],
    );
}

#[test]
fn receivers_py() {
    check_receivers(
        Py,
        &[
            ("exact", 30),
            ("subtype", 25),
            ("alias", 75),
            ("unknown", 110),
            ("shadowed", 115),
            ("vague alias", 35),
            ("vague exact", 17),
            ("vague subtype", 20),
            ("no note: param", 25),
            ("no note: annotation", 16),
            ("no note: constructor", 23),
            ("no note: assignment", 10),
            ("no note: subclass", 28),
        ],
    );
}

#[test]
fn receivers_go() {
    check_receivers(
        Go,
        &[
            ("exact", 26),
            ("subtype", 70),
            ("alias", 50),
            ("unknown", 110),
            ("shadowed", 115),
            ("vague alias", 23),
            ("vague exact", 12),
            ("vague subtype", 44),
            ("no note: param", 20),
            ("no note: annotation", 13),
            ("no note: constructor", 25),
            ("no note: assignment", 5),
            ("no note: subclass", 17),
        ],
    );
}

/// The scan reads no Rust or Java yet: no change, no note, no warning, even
/// for a sure use. When it learns to, these languages belong above.
#[test]
fn rust_and_java_are_not_scanned() {
    let repos = [Rust, Java].map(|l| (l, changed_repo(l)));
    let input = (0usize..2).prop_flat_map(|i| {
        let lang = [Rust, Java][i];
        (Just(i), prop::collection::vec(a_use(lang), 1..=4))
    });
    let counts = Counts::default();
    // Nothing to vary beyond the shapes, so a quarter of the cases.
    let cases = config().cases / 4;
    TestRunner::new(Config { cases, ..config() })
        .run(&input, |(i, uses)| {
            let (lang, repo) = &repos[i];
            let paths: Vec<String> = (0..uses.len()).map(|i| lang.use_path(i)).collect();
            for (i, u) in uses.iter().enumerate() {
                write(&repo.wts[1], &paths[i], u.render(*lang, i).0);
                if u.expect == Note {
                    counts.hit(format!("{lang:?} use"));
                }
            }
            let report = scan(&repo.opts(0));
            for p in &paths {
                fs::remove_file(repo.wts[1].join(p)).unwrap();
            }
            let report = report.map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert!(report.warnings.is_empty(), "{:?}", report.warnings);
            prop_assert!(report.changes.is_empty() && report.notes.is_empty());
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(&[("Rust use", 25), ("Java use", 25)]);
}

/// Damage to one file.
#[derive(Debug, Clone)]
enum Damage {
    Truncate(Index),
    Insert(Index, String),
    /// Junk in a comment line of its own, which the scan must read past.
    Comment(Index, String),
    NotUtf8(Index),
}

impl Damage {
    fn apply(&self, lang: Lang, text: &str) -> Vec<u8> {
        let cut = |at: &Index| {
            let mut at = at.index(text.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            text.split_at(at)
        };
        match self {
            Damage::Truncate(at) => cut(at).0.into(),
            Damage::Insert(at, junk) => {
                let (a, b) = cut(at);
                format!("{a}{junk}{b}").into()
            }
            Damage::Comment(at, junk) => {
                let (a, _) = cut(at);
                let (a, b) = text.split_at(a.rfind('\n').map_or(0, |i| i + 1));
                let mark = if lang == Py { "#" } else { "//" };
                let junk = junk.replace(char::is_control, "").replace('\u{2028}', "");
                format!("{a}{mark} {junk}\n{b}").into()
            }
            Damage::NotUtf8(at) => {
                let (a, b) = cut(at);
                [a.as_bytes(), b"\xff\xfe", b.as_bytes()].concat()
            }
        }
    }
}

fn damage() -> impl Strategy<Value = Damage> {
    let junk = || {
        prop_oneof![
            select(vec![
                "π",
                "é.",
                "\0",
                "\r\n",
                "'",
                "\"",
                "`",
                "{",
                "}",
                "(",
                ")",
                "/*",
                "'''",
                "import ",
                "from . import",
                "require('",
                "module",
                "\n",
                " ",
                "x",
                ";",
                "\n\n",
                "// π\n",
                "# π\n",
                "<<<<<<< a\n",
                "\u{2028}",
                "#",
                ".",
            ])
            .prop_map(str::to_string),
            ".{0,12}",
        ]
    };
    prop_oneof![
        3 => any::<Index>().prop_map(Damage::Truncate),
        3 => (any::<Index>(), junk()).prop_map(|(at, junk)| Damage::Insert(at, junk)),
        3 => (any::<Index>(), junk()).prop_map(|(at, junk)| Damage::Comment(at, junk)),
        1 => any::<Index>().prop_map(Damage::NotUtf8),
    ]
}

fn damaged(lang: Lang, text: &str, damage: &Option<Damage>) -> Vec<u8> {
    match damage {
        Some(d) => d.apply(lang, text),
        None => text.into(),
    }
}

/// Both scans of damaged files return `Ok`, and no scan thread panicked (a
/// panic there is caught and becomes a warning).
#[test]
fn damaged_input_never_panics() {
    let langs = [Ts, Py, Go, Rust, Java];
    let repos = langs.map(changed_repo);
    let input = prop_oneof![3 => 0usize..3, 1 => 3usize..5].prop_flat_map(move |i| {
        let some = |p| prop::option::weighted(p, damage());
        (Just(i), a_use(langs[i]), some(0.3), some(0.8))
    });
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&input, |(i, u, mine, theirs)| {
            let (lang, repo) = (langs[i], &repos[i]);
            let (text, _) = u.render(lang, 0);
            let path = lang.use_path(0);
            let cart = lang.cart().0;
            write(&repo.wts[0], cart, damaged(lang, &lang.changed(), &mine));
            write(&repo.wts[1], &path, damaged(lang, &text, &theirs));
            let out = scan(&repo.opts(0));
            let incoming = scan_incoming(&repo.opts(1));
            write(&repo.wts[0], cart, lang.changed());
            fs::remove_file(repo.wts[1].join(&path)).unwrap();

            let out = out.map_err(|e| TestCaseError::fail(e.to_string()))?;
            let incoming = incoming.map_err(|e| TestCaseError::fail(e.to_string()))?;
            let mut warnings = out.warnings.iter().chain(&incoming.warnings);
            prop_assert!(!warnings.any(|w| w.contains("panicked")), "{:?}", out);
            if !out.notes.is_empty() {
                if theirs.is_some() {
                    counts.hit(format!("{lang:?} note, user damaged"));
                }
                if mine.is_some() {
                    counts.hit("note, sender damaged");
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    counts.at_least(&[
        ("Ts note, user damaged", 6),
        ("Py note, user damaged", 8),
        ("Go note, user damaged", 6),
        ("note, sender damaged", 5),
    ]);
}

/// The receivers the property found hidden, shrunk, each next to what must
/// stay filtered: `(language, code, whether there is a note)`.
#[test]
fn regressions() {
    let table: &[(Lang, &str, bool)] = &[
        // An import under another name.
        (Ts, "export function @f(c: Al@f) { return c.charge(1); }", true),
        (Ts, "export function @f(c: Bl@f) { return c.charge(1); }", false),
        (Ts, "export function @f(c: Basket) { return c.charge(1); }", true),
        (Ts, "export function @f(c: Purse) { return c.charge(1); }", false),
        (Py, "def @f(c: Al@f):\n    return c.charge(1)", true),
        (Py, "def @f(c: Bl@f):\n    return c.charge(1)", false),
        (Py, "def @f(c: Basket):\n    return c.charge(1)", true),
        // A class held in a constant, here and in another file.
        (Ts, "export function @f(c: Trolley) { return c.charge(1); }", true),
        (Ts, "export function @f(c: Wagon) { return c.charge(1); }", true),
        (Ts, "export function @f(c: Wallet) { return c.charge(1); }", false),
        (Ts, "const K@f = Cart;\nexport function @f() { return new K@f().charge(1); }", true),
        (Ts, "import K@f = ns.Cart;\nexport function @f() { return new K@f().charge(1); }", true),
        (Py, "def @f(c: Trolley):\n    return c.charge(1)", true),
        (Py, "def @f(c: Wagon):\n    return c.charge(1)", true),
        (Py, "def @f(c: Wallet):\n    return c.charge(1)", false),
        (Py, "type K@f = Cart\n\n\ndef @f(c: K@f):\n    return c.charge(1)", true),
        // A class held in a parameter, a loop variable or a property.
        (Ts, "export function @f(Card) { return new Card().charge(1); }", true),
        (Ts, "export function @f(xs) { for (const Cls of xs) { new Cls().charge(1); } }", true),
        (Ts, "const { Cart: K@f } = require('./cart');\nexport function @f() { return new K@f().charge(1); }", true),
        (Ts, "const { Card: K } = require('./card');\nconst { Wallet } = require('./alias');\nexport function @f() { return new Wallet().charge(1); }", false),
        (Ts, "const lib = require('./card');\nexport function @f() { return new lib.Card().charge(1); }", false),
        (Ts, "export class @f { Card = Cart; go() { return new this.Card().charge(1); } }", true),
        (Ts, "export function @f() { return new other.Card().charge(1); }", false),
        (Py, "def @f(Card):\n    return Card().charge(1)", true),
        (Py, "class K@f:\n    pass\n\n\ndef @f(K@f):\n    return K@f().charge(1)", true),
        (Py, "class @f:\n    Kind = Cart\n\n    def go(self):\n        return self.Kind().charge(1)", true),
        (Py, "def @f():\n    return other.Card().charge(1)", false),
        // A wrapper type.
        (Ts, "export function @f(c: Readonly<Cart>) { return c.charge(1); }", true),
        (Ts, "export function @f(c: Readonly<Card>) { return c.charge(1); }", false),
        (Ts, "export function @f(c: Map<string, Cart>) { return c.charge(1); }", false),
        // `typing.Any` and `typing.Self`.
        (Py, "def @f(c: typing.Any):\n    return c.charge(1)", true),
        (Py, "class @f:\n    def go(self, c: typing.Self):\n        return c.charge(1)", true),
        // `self` bound again.
        (Py, "class @f:\n    def go(self):\n        self = Cart()\n        return self.charge(1)", true),
        (Py, "class @f:\n    def go(self, xs):\n        return map(lambda self: self.charge(1), xs)", true),
        (Py, "class @f:\n    def go(self, xs):\n        for self in xs:\n            self.charge(1)", true),
        (Py, "class @f:\n    def go(self, n):\n        return self.charge(n)", false),
        // The type parameters of a generic receiver.
        (Go, "type K@f[T any] struct{}\n\nfunc (k *K@f[U]) @f(c U) int { return c.Charge(1) }", true),
        (Go, "type K@f[T any] struct{}\n\nfunc (k *K@f[U]) @f(c billing.Card) int { return c.Charge(1) }", false),
    ];
    for lang in [Ts, Py, Go] {
        let repo = changed_repo(lang);
        let rows: Vec<_> = table.iter().filter(|r| r.0 == lang).collect();
        let mut files = Vec::new();
        let mut want = BTreeSet::new();
        for (i, (_, text, note)) in rows.iter().enumerate() {
            let u = Use {
                tag: String::new(),
                template: (*text).into(),
                receiver: "c",
                pad: false,
                expect: Note,
            };
            let (text, entity) = u.render(lang, i);
            files.push((lang.use_path(i), text));
            if *note {
                want.insert(entity);
            }
        }
        let got = noted(&repo, &files).unwrap();
        let text = |e: &String| files.iter().find(|(p, _)| e.starts_with(&format!("{p}::")));
        let wrong: Vec<_> = got.symmetric_difference(&want).map(text).collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
