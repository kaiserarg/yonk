//! A base class constructor whose parameters one side changed, and a
//! `super().__init__(..)` call the other side wrote for the old ones (bead
//! yonk-1lp83.22), reduced from home-assistant/core 27625a946 and 2fe8e7727.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// constructor, on the side that adds the call, and in the merge.
type File = (&'static str, [String; 4]);

/// `text` with the parameters of the base constructor put in for `{P}`.
fn versions(text: &str, [old, new, kept]: [&str; 3]) -> [String; 4] {
    [old, new, old, kept].map(|p| text.replace("{P}", p))
}

/// The arity findings, as (path, symbol, side, message), with the
/// constructor changed by `side`.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<(String, String, MergeSide, String)> {
    for (path, texts) in files {
        for src in texts {
            let lang = Language::from_path(Path::new(path)).expect("a known language");
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {path}: {parsed:?}\n{src}");
        }
    }
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, class, call, merged])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (class, call),
                MergeSide::Theirs => (call, class),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
        .into_iter()
        .filter(|f| f.kind == FindingKind::ArityMismatch)
        .map(|f| {
            let side = f.side.expect("the changing side");
            (f.path.expect("a path"), f.symbol, side, f.message)
        })
        .collect()
}

fn reported(name: &str, files: &[File], path: &str, symbol: &str) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let got: Vec<_> = findings(name, files, side)
            .into_iter()
            .map(|(path, symbol, side, _)| (path, symbol, side))
            .collect();
        assert_eq!(
            got,
            [(path.to_string(), symbol.to_string(), side)],
            "{name} ({side:?} changed the constructor)"
        );
    }
}

fn quiet(name: &str, files: &[File]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(
            findings(name, files, side),
            [],
            "{name} ({side:?} changed the constructor)"
        );
    }
}

const BASE: &str = "class B:\n    def __init__(self{P}):\n        pass\n";
const SUB: &str = "\n\nclass S(B):\n    def __init__(self, a):\n        super().__init__(a)\n";
const PARAMS: [&str; 3] = [", a", ", a, b, c", ", a, b, c"];

/// `base` and, on the calling side, `sub`, in one file.
fn one(base: &str, sub: &str, params: [&str; 3]) -> Vec<File> {
    let mut texts = versions(base, params);
    texts[2].push_str(sub);
    texts[3].push_str(sub);
    vec![("x.py", texts)]
}

/// `base` in `app/x.py`, and `sub` in `app/y.py`, which the calling side adds.
fn two(base: &str, sub: &str) -> Vec<File> {
    vec![
        ("app/x.py", versions(base, PARAMS)),
        ("app/y.py", ["", "", sub, sub].map(str::to_string)),
    ]
}

const NOBO: &str = "class NoboBaseEntity:
    _attr_should_poll = False

    def __init__(self{P}) -> None:
        self._nobo = hub

    async def async_added_to_hass(self) -> None:
        self._nobo.register_callback(self._after_update)
";
const NOBO_PARAMS: [&str; 3] = [
    ", hub: nobo",
    ", hass: HomeAssistant, hub: nobo, entry_id: str",
    ", hass: HomeAssistant, hub: nobo, entry_id: str",
];
const NOBO_SWITCH: &str = "

class NoboDisableGlobalOverrideSwitch(NoboBaseEntity):
    _attr_translation_key = \"disable\"

    def __init__(self, hub: nobo) -> None:
        super().__init__(hub)
        self._attr_unique_id = hub.hub_serial
";

#[test]
fn the_reduced_real_case_in_one_file() {
    let files = one(NOBO, NOBO_SWITCH, NOBO_PARAMS);
    reported("nobo", &files, "x.py", "NoboBaseEntity.__init__");
    assert_eq!(
        findings("nobo", &files, MergeSide::Ours)[0].3,
        "ours changed `NoboBaseEntity.__init__` to take 3 arguments, but theirs added 1 call \
         with 1 argument that the merge kept"
    );
}

#[test]
fn the_reduced_real_case_across_two_files() {
    let switch = format!("from .entity import NoboBaseEntity\n{NOBO_SWITCH}");
    let entity = "homeassistant/components/nobo_hub/entity.py";
    let path = "homeassistant/components/nobo_hub/switch.py";
    let added = ["", "", &switch, &switch].map(str::to_string);
    let files = [(entity, versions(NOBO, NOBO_PARAMS)), (path, added)];
    reported("nobo", &files, path, "NoboBaseEntity.__init__");
}

#[rustfmt::skip]
#[test]
fn a_call_for_the_old_base_constructor_is_reported() {
    for (name, base, sub) in [
        ("Base.__init__", BASE, "\n\nclass S(B):\n    def __init__(self, a):\n        B.__init__(self, a)\n"),
        ("Base.__init__, typed self", BASE, "\n\nclass S(B):\n    def __init__(self: T, a):\n        B.__init__(self, a)\n"),
        ("under an if, with a comment", BASE, "\n\nclass S(B):\n    def __init__(self, a):\n        if a:\n            super().__init__(\n                a,  # one\n            )\n"),
        ("generator argument", BASE, "\n\nclass S(B):\n    def __init__(self, a):\n        super().__init__(i for i in a)\n"),
        ("a middle class without __init__", BASE, "\n\nclass M(B):\n    n = 1\n\n\nclass S(M):\n    def __init__(self, a):\n        super().__init__(a)\n"),
        ("ABC", "from abc import ABC\n\n\nclass B(ABC):\n    def __init__(self{P}):\n        pass\n", SUB),
        ("abc.ABC", "import abc\n\n\nclass B(abc.ABC):\n    def __init__(self{P}):\n        pass\n", SUB),
        ("Exception", "class B(Exception):\n    def __init__(self{P}):\n        pass\n", SUB),
        ("object", "class B(object):\n    def __init__(self{P}):\n        pass\n", SUB),
        ("an unrelated class with two bases", "class D(X, Y):\n    pass\n\n\nclass B:\n    def __init__(self{P}):\n        pass\n", SUB),
        ("two calls", BASE, "\n\nclass S(B):\n    def __init__(self, a):\n        if a:\n            super().__init__(a)\n        else:\n            super().__init__(0)\n"),
    ] {
        reported(name, &one(base, sub, PARAMS), "x.py", "B.__init__");
    }
    let removed = [", a, b", ", a", ", a"];
    let sub = SUB.replace("__init__(a)", "__init__(a, 1)");
    reported("parameter removed", &one(BASE, &sub, removed), "x.py", "B.__init__");
}

#[test]
fn an_imported_base_is_followed() {
    for (name, import) in [
        ("relative", "from .x import B\n"),
        ("absolute", "from app.x import A, B\n"),
    ] {
        let files = two(BASE, &format!("{import}{SUB}"));
        reported(name, &files, "app/y.py", "B.__init__");
    }
    // A class between them, in a third file neither side changes.
    let mut files = two(BASE, &format!("from .m import M\n{}", SUB.replace("(B)", "(M)")));
    let middle = "from .x import B\n\n\nclass M(B):\n    pass\n";
    files.push(("app/m.py", [(); 4].map(|()| middle.to_string())));
    reported("middle file", &files, "app/y.py", "B.__init__");
}

#[rustfmt::skip]
#[test]
fn an_unclear_base_is_no_finding() {
    let init = "    def __init__(self{P}):\n        pass\n";
    for (name, head) in [
        ("unknown base above", "class B(z.C):\n"),
        ("imported unknown base above", "from z import C\n\n\nclass B(C):\n"),
        ("unknown name above", "class B(C):\n"),
        ("two bases above", "class A:\n    pass\n\n\nclass C:\n    pass\n\n\nclass B(A, C):\n"),
        ("Generic", "from typing import Generic\n\n\nclass B(Generic[T]):\n"),
        ("type parameter", "class B[T]:\n"),
        ("metaclass", "class B(metaclass=M):\n"),
        ("splat bases", "class B(*bases):\n"),
        ("cycle", "class A(B):\n    pass\n\n\nclass B(A):\n"),
        ("decorated class", "@wrap\nclass B:\n"),
        ("decorated __init__", "class B:\n    @wrap\n"),
        ("__new__", "class B:\n    def __new__(cls, *a):\n        return object.__new__(cls)\n\n"),
        ("__init_subclass__", "class B:\n    def __init_subclass__(cls):\n        cls.__init__ = None\n\n"),
        ("conditional class", "if x:\n    class B:\n        pass\n\n\nclass B:\n"),
        ("wildcard import", "from z import *\n\n\nclass B:\n"),
        ("Exception rebound", "from z import Exception\n\n\nclass B(Exception):\n"),
    ] {
        quiet(name, &one(&format!("{head}{init}"), SUB, PARAMS));
    }
    for (name, tail) in [
        ("rebound", "\n\nB = wrap(B)\n"),
        ("patched", "\n\nB.__init__ = wrap(B.__init__)\n"),
        ("setattr", "\n\nsetattr(B, \"__init__\", f)\n"),
        ("defined twice", "\n\nclass B:\n    pass\n"),
        ("rebound through global", "\n\ndef g():\n    global B\n    B = f()\n"),
    ] {
        quiet(name, &one(&format!("{BASE}{tail}"), SUB, PARAMS));
    }
}

#[rustfmt::skip]
#[test]
fn an_unclear_calling_class_is_no_finding() {
    let sub = |head: &str| format!("\n\n{head}\n    def __init__(self, a):\n        super().__init__(a)\n");
    for (name, sub) in [
        ("two bases", sub("class S(B, C):")),
        ("two bases, the other in the merge", sub("class C:\n    pass\n\n\nclass S(B, C):")),
        ("unknown base", sub("class S(C):")),
        ("no base", sub("class S:")),
        ("dotted base", sub("class S(x.B):")),
        ("metaclass", sub("class S(B, metaclass=M):")),
        ("class keyword", sub("class S(B, k=1):")),
        ("decorated class", sub("@wrap\nclass S(B):")),
        ("decorated __init__", sub("class S(B):\n    @wrap")),
        ("__new__", sub("class S(B):\n    def __new__(cls, a):\n        return object.__new__(cls)\n")),
        ("nested class", "\n\nclass O:\n    class S(B):\n        def __init__(self, a):\n            super().__init__(a)\n".to_string()),
        ("another method", "\n\nclass S(B):\n    def reset(self, a):\n        super().__init__(a)\n".to_string()),
        ("diamond", format!("{SUB}\n\nclass C(B):\n    pass\n\n\nclass D(S, C):\n    pass\n")),
        ("diamond further down", format!("{SUB}\n\nclass C(B):\n    pass\n\n\nclass E(S):\n    pass\n\n\nclass D(E, C):\n    pass\n")),
        ("diamond at the middle class", "\n\nclass M(B):\n    pass\n\n\nclass S(M):\n    def __init__(self, a):\n        super().__init__(a)\n\n\nclass D(C, M):\n    pass\n".to_string()),
    ] {
        quiet(name, &one(BASE, &sub, PARAMS));
    }
    // The class with two bases knows the calling one by another name.
    let mut files = one(BASE, SUB, PARAMS);
    let other = "from x import S as T\n\n\nclass D(T, C):\n    pass\n";
    files.push(("z.py", ["", "", other, other].map(str::to_string)));
    quiet("diamond through an alias", &files);
}

#[rustfmt::skip]
#[test]
fn a_constructor_replaced_from_another_file_is_no_finding() {
    for (name, other) in [
        ("assigned", "import x\n\nx.B.__init__ = f\n"),
        ("assigned in a tuple", "import x\n\nx.B.__init__, y = f, 1\n"),
        ("setattr", "import x\n\nsetattr(x.B, \"__init__\", f)\n"),
        ("monkeypatch", "def test_b(monkeypatch):\n    monkeypatch.setattr(x.B, '__init__', f)\n"),
    ] {
        let mut files = one(BASE, SUB, PARAMS);
        files.push(("z.py", [(); 4].map(|()| other.to_string())));
        quiet(name, &files);
    }
    // Reading one, or setting another attribute, replaces nothing.
    let other = "import x\n\ndoc = x.B.__init__.__doc__\nsetattr(x.B, \"n\", 1)\n";
    let mut files = one(BASE, SUB, PARAMS);
    files.push(("z.py", [(); 4].map(|()| other.to_string())));
    reported("only read", &files, "x.py", "B.__init__");
}

#[rustfmt::skip]
#[test]
fn an_unclear_call_is_no_finding() {
    for (name, body) in [
        ("*args", "super().__init__(*a)"),
        ("*args after one", "super().__init__(a, *a)"),
        ("**kwargs", "super().__init__(a, **a)"),
        ("keyword", "super().__init__(a=a)"),
        ("super with arguments", "super(S, self).__init__(a)"),
        ("not self", "B.__init__(a, a)"),
        ("not the base", "C.__init__(self, a)"),
        ("no arguments at all", "B.__init__()"),
        ("caught", "try:\n            super().__init__(a)\n        except TypeError:\n            super().__init__(a, 1, 2)"),
        ("suppressed", "with suppress(TypeError):\n            super().__init__(a)"),
        ("lambda", "self.f = lambda: super().__init__(a)"),
        ("nested function", "def f():\n            super().__init__(a)"),
        ("super shadowed", "super = pick()\n        super().__init__(a)"),
        ("super a local function", "def super():\n            pass\n\n        super().__init__(a)"),
        ("base shadowed", "B = pick()\n        B.__init__(self, a)"),
    ] {
        let sub = format!("\n\nclass S(B):\n    def __init__(self, a):\n        {body}\n");
        quiet(name, &one(BASE, &sub, PARAMS));
    }
    for (name, head) in [
        ("super imported", "from builtins import super\n\n\n"),
        ("super defined", "def super():\n    pass\n\n\n"),
        ("super assigned under an if", "if x:\n    super = f\n\n\n"),
    ] {
        quiet(name, &one(&format!("{head}{BASE}"), SUB, PARAMS));
    }
    let sub = "\n\nclass S(B):\n    def __init__(self, B, a):\n        B.__init__(self, a)\n";
    quiet("base a parameter", &one(BASE, sub, PARAMS));
}

#[rustfmt::skip]
#[test]
fn an_unclear_import_is_no_finding() {
    for (name, import) in [
        ("no import", "import os\n"),
        ("another module", "from .z import B\n"),
        ("alias", "from .x import A as B\n"),
        ("wildcard", "from .x import *\n"),
        ("wildcard beside it", "from .x import B\nfrom z import *\n"),
        ("rebound", "from .x import B\n\nB = wrap(B)\n"),
        ("imported twice", "from .x import B\nfrom .z import B\n"),
        ("either module", "try:\n    from .x import B\nexcept ImportError:\n    from .z import B\n"),
        ("conditional", "if x:\n    from .x import B\n"),
        ("def of the name", "from .x import B\n\n\ndef B():\n    pass\n"),
        ("above the root", "from ...x import B\n"),
        ("same-named class here", "class B:\n    def __init__(self, a):\n        pass\n"),
    ] {
        quiet(name, &two(BASE, &format!("{import}{SUB}")));
    }
    let mut files = two(BASE, &format!("from app.x import B\n{SUB}"));
    files.push(("src/app/x.py", versions(BASE, PARAMS)));
    quiet("two files the import may name", &files);
}

#[rustfmt::skip]
#[test]
fn an_unclear_or_compatible_signature_is_no_finding() {
    let same = |old, new| [old, new, new];
    for (name, params) in [
        ("default", same(", a", ", a, b=1")),
        ("typed default", same(", a", ", a, b: int = 1")),
        ("keyword-only", same(", a", ", a, *, b")),
        ("unchanged", same(", a", ", a")),
        ("renamed", same(", a", ", z")),
        ("*args in the new one", same(", a", ", a, b, *c")),
        ("*args in the old one", same(", a, *c", ", a, b")),
        ("**kwargs in the new one", same(", a", ", a, b, **c")),
        ("**kwargs in the old one", same(", a, **c", ", a, b")),
        ("the merge kept the old one", [", a", ", a, b", ", a"]),
        ("the merge has a third one", [", a", ", a, b", ", a, b, c"]),
        ("the call never fitted", same(", a, b", ", a, b, c")),
    ] {
        quiet(name, &one(BASE, SUB, params));
    }
    let fits = SUB.replace("__init__(a)", "__init__(a, 1, 2)");
    quiet("a call that fits the new one", &one(BASE, &fits, PARAMS));

    // Both sides changed it.
    let mut files = one(BASE, SUB, PARAMS);
    files[0].1[2] = format!("{}{SUB}", BASE.replace("{P}", ", a, b"));
    quiet("both sides", &files);

    // The changing side has the same call: it broke that one itself.
    let mut files = one(BASE, SUB, PARAMS);
    files[0].1[1].push_str(SUB);
    quiet("a stale call on the changing side", &files);
}

/// Each class used to be resolved by walking its whole file again, which made
/// the check quadratic: over a minute on the first file alone.
#[test]
fn many_classes_are_resolved_in_linear_time() {
    let init = "    def __init__(self, a):\n        super().__init__()\n        self.a = a\n";
    let head = "import torch.nn as nn\n";
    let mut unrelated = head.to_string();
    let mut family = String::new();
    let mut chain = String::from("\n\nclass C0(B):\n    pass\n");
    for i in 0..600 {
        unrelated.push_str(&format!("\n\nclass K{i}(nn.Module):\n{init}"));
        family.push_str(&SUB.replace("class S", &format!("class S{i}")));
        chain.push_str(&format!("\n\nclass C{}(C{i}):\n    pass\n", i + 1));
    }
    let start = std::time::Instant::now();

    let mut files = one(BASE, SUB, PARAMS);
    files.push(("models.py", [(); 4].map(|()| unrelated.clone())));
    reported("beside a large file", &files, "x.py", "B.__init__");

    let files = one(BASE, &family, PARAMS);
    reported("a large family", &files, "x.py", "B.__init__");
    let message = &findings("a large family", &files, MergeSide::Ours)[0].3;
    assert!(message.contains("added 600 calls"), "{message}");

    let last = SUB.replace("(B)", "(C600)");
    let files = one(BASE, &format!("{chain}{last}"), PARAMS);
    reported("a long chain", &files, "x.py", "B.__init__");

    let took = start.elapsed();
    // Far above what it takes, even unoptimized on a busy machine.
    assert!(took.as_secs() < 60, "{took:?}");
}
