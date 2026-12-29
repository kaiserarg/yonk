use super::super::scan::{scan_file, DeferredKey, ANY_MEMBER};
use super::super::{ChangedEntity, TestMap};
use crate::Language;

/// Split symbols (`C.m`) and `(class, whole)` of a TypeScript source.
fn split(lang: Language, src: &str) -> (Vec<String>, Vec<(String, bool)>) {
    let scan = scan_file(lang, src).expect("parses");
    let members = scan
        .symbols
        .iter()
        .map(|s| s.name.clone())
        .filter(|n| n.contains('.'))
        .collect();
    let classes = scan
        .classes
        .iter()
        .map(|c| (c.name.clone(), c.whole))
        .collect();
    (members, classes)
}

/// (what, language, source, split symbols, `(class, whole)`).
type SplitCase<'a> = (
    &'a str,
    Language,
    &'a str,
    &'a [&'a str],
    &'a [(&'a str, bool)],
);

#[test]
fn which_classes_and_members_split() {
    let ts = Language::TypeScript;
    let js = Language::JavaScript;
    let cases: &[SplitCase] = &[
        (
            "plain class: methods split; protocol names, accessors with a setter, private methods, fields stay",
            ts,
            "export class C {\n  x = 1;\n  #p = 2;\n  run() { return 1; }\n  static make() { return new C(); }\n  get size2() { return 1; }\n  set size2(v) {}\n  toString() { return ''; }\n  then() {}\n  [Symbol.iterator]() {}\n  #hidden() {}\n}\n",
            &["C.make", "C.run"],
            &[("C", false)],
        ),
        (
            "not exported, JavaScript",
            js,
            "class C {\n  run() { return 1; }\n}\nexport default C;\n",
            &["C.run"],
            &[("C", false)],
        ),
        (
            "a base names a class: the graph decides",
            js,
            "class A { a() {} }\nclass B extends A { b() {} }\n",
            &["A.a", "B.b"],
            &[("A", false), ("B", false)],
        ),
        (
            "decorated class",
            ts,
            "@Component()\nexport class C {\n  run() { return 1; }\n}\n",
            &[],
            &[("C", true)],
        ),
        (
            "decorated member",
            ts,
            "export class C {\n  @Input() run() { return 1; }\n  other() {}\n}\n",
            &[],
            &[("C", true)],
        ),
        (
            "static block",
            js,
            "class C {\n  static { C.init(); }\n  run() {}\n}\n",
            &[],
            &[("C", true)],
        ),
        (
            "passed to a top-level call",
            js,
            "class C {\n  run() {}\n}\nObject.assign(C.prototype, mixin);\n",
            &[],
            &[("C", true)],
        ),
        (
            "two classes of one name",
            js,
            "class C {\n  run() {}\n}\nif (x) {\n  class C {\n    run() {}\n  }\n}\n",
            &[],
            &[("C", true), ("C", true)],
        ),
        (
            "nested in a function",
            js,
            "function f() {\n  class C {\n    run() {}\n  }\n  return C;\n}\n",
            &[],
            &[("C", true)],
        ),
        (
            "extends an expression",
            js,
            "class C extends mixin(Base) {\n  run() {}\n}\n",
            &[],
            &[("C", true)],
        ),
        (
            "a method named by a string",
            js,
            "class C {\n  ['run']() {}\n  other() {}\n}\n",
            &[],
            &[("C", true)],
        ),
        (
            "overloads are one member; abstract ones too",
            ts,
            "export abstract class C {\n  abstract kind(): string;\n  f(a: number): void;\n  f(a: string): void;\n  f(a: any) {}\n}\n",
            &["C.f", "C.kind"],
            &[("C", false)],
        ),
    ];
    for (what, lang, src, members, classes) in cases {
        let (got_members, got_classes) = split(*lang, src);
        assert_eq!(got_members, *members, "{what}: members");
        let classes: Vec<(String, bool)> =
            classes.iter().map(|(n, w)| (n.to_string(), *w)).collect();
        assert_eq!(got_classes, classes, "{what}: classes");
    }
}

#[test]
fn computed_lookups_mention_every_member() {
    let any = ANY_MEMBER.to_string();
    let class_any = format!("{ANY_MEMBER}C");
    // (what, source of function or class `f`/`C`, whether `f`'s or
    // `C.m`'s mentions hold `*`, `*C`)
    let cases: &[(&str, &str, &str, Option<&String>)] = &[
        (
            "built key",
            "function f(o, n) { return o['get' + n](); }",
            "f",
            Some(&any),
        ),
        (
            "template key",
            "function f(o, n) { return o[`${n}s`]; }",
            "f",
            Some(&any),
        ),
        (
            "called key",
            "function f(o, n) { return o[norm(n)](); }",
            "f",
            Some(&any),
        ),
        (
            "Reflect",
            "function f(o, n) { return Reflect.get(o, n); }",
            "f",
            Some(&any),
        ),
        ("eval", "function f(s) { return eval(s); }", "f", Some(&any)),
        (
            "lists names",
            "function f(o) { return Object.getOwnPropertyNames(o); }",
            "f",
            Some(&any),
        ),
        (
            "destructures by a built key",
            "function f(o, n) { const { ['x' + n]: v } = o; return v; }",
            "f",
            Some(&any),
        ),
        (
            "own class by a built key",
            "class C { m(u) { return this[u.toLowerCase()]; } n() {} }",
            "C.m",
            Some(&class_any),
        ),
        (
            "own class from an arrow function",
            "class C { m(us) { return us.map((u) => this['a' + u]); } n() {} }",
            "C.m",
            Some(&class_any),
        ),
        (
            "`this` of a nested function is not the class",
            "class C { m(u) { return function () { return this['a' + u]; }; } n() {} }",
            "C.m",
            Some(&any),
        ),
        (
            "variable key",
            "function f(o, k) { return o[k](); }",
            "f",
            None,
        ),
        (
            "property key",
            "function f(o, a) { return o[a.unit]; }",
            "f",
            None,
        ),
        (
            "index arithmetic",
            "function f(a, i) { return a[i + 1]; }",
            "f",
            None,
        ),
        (
            "literal object",
            "function f(k) { return { a: 1 }[k + 'x']; }",
            "f",
            None,
        ),
        (
            "custom prototype",
            r#"function f(k, X) { return { __proto__: X, a: 1 }[k + 'x']; }"#,
            "f",
            Some(&any),
        ),
        (
            "quoted prototype",
            r#"function f(k, X) { return { '__proto__': X }[k + 'x']; }"#,
            "f",
            Some(&any),
        ),
        (
            "later prototype",
            r#"function f(k, X) { return { a: 1, "__proto__": X }[k + 'x']; }"#,
            "f",
            Some(&any),
        ),
        (
            "escaped prototype",
            r#"function f(k, X) { return { "\u005f_proto__": X }[k + 'x']; }"#,
            "f",
            Some(&any),
        ),
        (
            "called inherited member",
            r#"function f(k, X) { return { __proto__: X }[k + 'x'](); }"#,
            "f",
            Some(&any),
        ),
        (
            "setPrototypeOf result",
            r#"function f(k, X) { return Object.setPrototypeOf({}, X)[k + 'x']; }"#,
            "f",
            Some(&any),
        ),
        (
            "empty object",
            r#"function f(k, X) { return {}[k + 'x']; }"#,
            "f",
            None,
        ),
        (
            "spread object",
            r#"function f(k, X) { return { a: 1, ...X }[k + 'x']; }"#,
            "f",
            None,
        ),
        (
            "literal array",
            r#"function f(k, X) { return ["a", "b"][k + 'x']; }"#,
            "f",
            None,
        ),
        // A key function returning only string literals names only them
        // (bead yonk-kh18): luxon's `Duration.get`.
        (
            "own class by a static key function of literals",
            "class C {\n  static norm(u) {\n    const n = { hour: 'hours', hours: 'hours' }[u ? u.toLowerCase() : u];\n    if (!n) throw new Error(u);\n    return n;\n  }\n  value(u) { return this[C.norm(u)]; }\n  get hours() { return 1; }\n}",
            "C.value",
            None,
        ),
        (
            "key function of literals",
            "function norm(u) { const n = { h: 'hours' }[u]; return n || 'minutes'; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            None,
        ),
        (
            "key function choosing between literals",
            "function norm(u) { if (u === 'h') return 'hours'; return u === 'm' ? ('minutes') : ['days', 'weeks'][0]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            None,
        ),
        (
            "key function whose nested function returns a parameter",
            "function norm(u) { const g = () => u; return 'hours'; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            None,
        ),
        (
            "destructured by a key function of literals",
            "function norm(u) { return 'hours'; }\nfunction f(o, u) { const { [norm(u)]: v } = o; return v; }",
            "f",
            None,
        ),
        (
            "key function may return its parameter",
            "function norm(u) { return u === 'h' ? 'hours' : u; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function returns a call",
            "function norm(u) { return u.toLowerCase(); }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function reassigns its variable",
            "function norm(u) { let n = 'hours'; n = u; return n; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function reassigns its variable in parentheses",
            "function norm(u) { let n = 'hours'; (n) = u; return n; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function destructures into its variable",
            "function norm(u) { let n = 'hours'; ({ n } = u); return n; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function returns a variable declared only in a block",
            "let n = 'x';\nfunction norm(u) { if (u) { const n = 'hours'; } return n; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function looks up a module constant",
            "const UNITS = { h: 'hours' };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            None,
        ),
        (
            "key function reads a module constant guarded by `in`",
            "const UNITS = { h: 'hours' };\nfunction norm(u) { if (!(u in UNITS)) return 'minutes'; return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            None,
        ),
        (
            "module constant has another read-only property access",
            "const UNITS = { h: 'hours' };\nfunction norm(u) { return UNITS[u]; }\nfunction hours() { return UNITS.h; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            None,
        ),
        (
            "key function returns a local read from a module constant",
            "const UNITS = { h: 'hours' };\nfunction norm(u) { const n = UNITS[u]; return n || 'minutes'; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            None,
        ),
        (
            "lookup table with escaped write",
            r#"const UNITS = { h: 'hours' }; UN\u0049TS.h = "min" + "utes";
function norm(u) { return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "lookup table with escaped indexed write",
            r#"const UNITS = { h: 'hours' }; UN\u{49}TS[k] = u;
function norm(u) { return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "lookup table with escaped alias",
            r#"const UNITS = { h: 'hours' }; const T = UN\u0049TS;
function norm(u) { return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "lookup table with escaped parameter",
            r#"const UNITS = { h: 'hours' }; function g(UN\u0049TS) {}
function norm(u) { return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "lookup table with shadowed escaped declaration",
            r#"const UN\u0049TS = { h: 'hours' }; function g(UNITS) {}
function norm(u) { return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "lookup table with escaped lookup",
            r#"const UNITS = { h: 'hours' };
function norm(u) { return UN\u0049TS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "lookup table with matching escaped spellings",
            r#"const UN\u0049TS = { h: 'hours' };
function norm(u) { return UN\u0049TS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            None,
        ),
        (
            "lookup table with dollar value",
            r#"const UNITS = { h: '$hours' };
function norm(u) { return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "lookup table with escaped value",
            r#"const UNITS = { h: 'min\u0075tes' };
function norm(u) { return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "lookup table with punctuated value",
            r#"const UNITS = { h: 'a-b' };
function norm(u) { return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "lookup table with space value",
            r#"const UNITS = { h: 'a b' };
function norm(u) { return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }"#,
            "f",
            Some(&any),
        ),
        (
            "exported lookup table",
            "export const UNITS = { h: 'hours' };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "mutable `let` lookup table",
            "let UNITS = { h: 'hours' };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "mutable `var` lookup table",
            "var UNITS = { h: 'hours' };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table property assigned",
            "const UNITS = { h: 'hours' };\nUNITS.h = u;\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table computed property assigned",
            "const UNITS = { h: 'hours' };\nUNITS[k] = u;\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table property appended to",
            "const UNITS = { h: 'hours' };\nUNITS.h += u;\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table property updated",
            "const UNITS = { h: 'hours' };\nUNITS.h++;\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table property assigned through an array pattern",
            "const UNITS = { h: 'hours' };\n[UNITS.h] = xs;\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table property assigned through an object pattern",
            "const UNITS = { h: 'hours' };\n({ a: UNITS.h } = o);\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table property assigned by `for in`",
            "const UNITS = { h: 'hours' };\nfor (UNITS.h in xs) {}\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table property deleted through parentheses",
            "const UNITS = { h: 'hours' };\ndelete (UNITS.h);\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table passed to a call",
            "const UNITS = { h: 'hours' };\nObject.assign(UNITS, x);\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table aliased",
            "const UNITS = { h: 'hours' };\nconst T = UNITS;\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table exported in an object",
            "const UNITS = { h: 'hours' };\nexport const all = { UNITS };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table exported by name",
            "const UNITS = { h: 'hours' };\nexport { UNITS };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table default-exported",
            "const UNITS = { h: 'hours' };\nexport default UNITS;\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table shadowed by a parameter",
            "const UNITS = { h: 'hours' };\nfunction norm(u, UNITS) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table has a non-string value",
            "const UNITS = { h: base };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table has a nested object value",
            "const UNITS = { h: { value: 'hours' } };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table has a template value",
            "const UNITS = { h: `hours` };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table has a spread",
            "const UNITS = { ...base, h: 'hours' };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table has a shorthand property",
            "const UNITS = { h };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table declared with another variable",
            "const UNITS = { h: 'hours' }, OTHER = { m: 'minutes' };\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table's prototype is written",
            "const UNITS = { h: 'hours' };\nUNITS.__proto__.x = u;\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "lookup table's inherited mutator is called",
            "const UNITS = { h: 'hours' };\nUNITS.__defineGetter__('x', g);\nfunction norm(u) { return UNITS[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function spreads into its lookup",
            "function norm(u) { return { ...base, h: 'hours' }[u]; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "async key function",
            "async function norm(u) { return 'hours'; }\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function shadowed by a parameter",
            "function norm(u) { return 'hours'; }\nfunction f(o, u, norm) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function passed around",
            "function norm(u) { return 'hours'; }\nexport const fns = { norm };\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "key function reassigned",
            "function norm(u) { return 'hours'; }\nnorm = (u) => u;\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "imported key function: deferred for graph resolution",
            "import { norm } from './norm.js';\nfunction f(o, u) { return o[norm(u)]; }",
            "f",
            None,
        ),
        (
            "optional call of a key function",
            "function norm(u) { return 'hours'; }\nfunction f(o, u) { return o[norm?.(u)]; }",
            "f",
            Some(&any),
        ),
        (
            "own class by a patched static key function",
            "class C {\n  static norm(u) { return 'hours'; }\n  value(u) { return this[C.norm(u)]; }\n}\nC.norm = (u) => u;",
            "C.value",
            Some(&class_any),
        ),
        (
            "own class by a static key function patched by a string key",
            "class C {\n  static norm(u) { return 'hours'; }\n  value(u) { return this[C.norm(u)]; }\n}\nC['norm'] = (u) => u;",
            "C.value",
            Some(&class_any),
        ),
        (
            "own class by a static key function of an aliased class",
            "class C {\n  static norm(u) { return 'hours'; }\n  value(u) { return this[C.norm(u)]; }\n}\nexport function f(x) { Object.assign(C, x); }",
            "C.value",
            Some(&class_any),
        ),
        (
            "own class by a static key function of a class passed in parentheses",
            "class C {\n  static norm(u) { return 'hours'; }\n  value(u) { return this[C.norm(u)]; }\n}\nexport function f(x) { Object.assign((C), x); }",
            "C.value",
            Some(&class_any),
        ),
        (
            "own class by a static key function of a class handed out",
            "class C {\n  static norm(u) { return 'hours'; }\n  value(u) { return this[C.norm(u)]; }\n}\nexport const all = [C];",
            "C.value",
            Some(&class_any),
        ),
        (
            "own class by a static key function: `new`, `instanceof`, `extends`, export are fine",
            "export default class C {\n  static norm(u) { return 'hours'; }\n  static of(x) { return x instanceof C ? x : new C(); }\n  value(u) { return this[C.norm(u)]; }\n}\nclass D extends C {}\nexport { D, C as Dur };",
            "C.value",
            None,
        ),
        (
            // Every use of `Duration` in luxon's real `src/duration.js` (at
            // the benchmark's pinned `f427515a38`; bead yonk-3iny): a
            // top-level factory, the key function handed to a helper as a
            // value (which can't replace it), static calls, and the name in
            // a string. On that file `Duration.get`'s mentions hold no
            // `*Duration`, and no symbol there mentions `*` at all.
            "own class by a static key function: luxon's uses of `Duration`",
            "const INVALID = 'Invalid C';\nfunction clone(dur, alts) { return new C({ ...dur, ...alts }); }\nfunction normalizeObject(obj, fn) { const out = {}; for (const k in obj) out[fn(k)] = obj[k]; return out; }\nexport default class C {\n  static fromObject(obj) {\n    if (typeof obj !== 'object') throw new Error(`C.fromObject: got ${obj}`);\n    return new C({ values: normalizeObject(obj, C.norm) });\n  }\n  static fromLike(x) { return C.isC(x) ? x : C.fromObject(x); }\n  static norm(u) {\n    const n = { hour: 'hours', hours: 'hours' }[u ? u.toLowerCase() : u];\n    if (!n) throw new Error(u);\n    return n;\n  }\n  static isC(o) { return (o && o.isLuxonC) || false; }\n  plus(d) { const dur = C.fromLike(d); return clone(this, dur); }\n  set(values) { return clone(this, { ...this.values, ...normalizeObject(values, C.norm) }); }\n  shiftTo(...units) { units = units.map((u) => C.norm(u)); return units; }\n  toString() { return `C { values: ${JSON.stringify(this.values)} }`; }\n  value(u) { return this[C.norm(u)]; }\n  get hours() { return 1; }\n}",
            "C.value",
            None,
        ),
        (
            "own class by an instance key method (a subclass may override it)",
            "class C {\n  norm(u) { return 'hours'; }\n  value(u) { return this[this.norm(u)]; }\n}",
            "C.value",
            Some(&class_any),
        ),
        (
            "own class by a static generator",
            "class C {\n  static *norm(u) { yield 'hours'; }\n  value(u) { return this[C.norm(u)]; }\n}",
            "C.value",
            Some(&class_any),
        ),
        (
            "captured receiver",
            "const ret = {};\nfunction f(k) { ret['x'+k]++; }",
            "f",
            Some(&any),
        ),
        (
            "captured in closure",
            "function f(k) { const ret = {}; return () => ret['x'+k]++; }",
            "f",
            Some(&any),
        ),
        (
            "shadowed receiver",
            "function f(k,obj) { const ret = {}; { const ret = obj; ret['x'+k]++; } }",
            "f",
            Some(&any),
        ),
        (
            "late declaration",
            "function f(k) { ret['x'+k]++; const ret = {}; }",
            "f",
            Some(&any),
        ),
        (
            "parameter update",
            "function f(o,k) { o['x'+k]++; }",
            "f",
            Some(&any),
        ),
        (
            "own update",
            "class C {\n f(k) { this['x'+k] += 1; }\n}",
            "C.f",
            Some(&class_any),
        ),
        (
            "ordinary read",
            "function f(k) { const ret = {}; return ret['x'+k]; }",
            "f",
            Some(&any),
        ),
        (
            "update RHS",
            "function f(k,o) { const ret = {}; ret[k] += o['x'+k]; }",
            "f",
            Some(&any),
        ),
        (
            "update key",
            "function f(k,o) { const ret = {}; ret[o['x'+k]]++; }",
            "f",
            Some(&any),
        ),
        ("written", "function f(o, k) { o['x' + k] = 1; }", "f", None),
        // Bead yonk-fr6y: luxon's `simpleParse` writes into its own `{}`
        // and reads `match[cursor + i]` with a loop counter `i`.
        (
            "write into a local object",
            "function f(keys, v) { const ret = {}; for (let i = 0; i < keys.length; i++) { ret[keys[i]] = v; } return ret; }",
            "f",
            None,
        ),
        (
            "luxon simpleParse: index plus a counter",
            "function f(...keys) {\n  return (match, cursor) => {\n    const ret = {};\n    let i;\n    for (i = 0; i < keys.length; i++) {\n      ret[keys[i]] = parseInteger(match[cursor + i]);\n    }\n    return [ret, null, cursor + i];\n  };\n}",
            "f",
            None,
        ),
        (
            "index plus a `for` counter",
            "function f(a, c) { for (let i = 0; i < 3; i += 1) { if ((i)) a[c + i](); } }",
            "f",
            None,
        ),
        (
            "index plus a `var` counter",
            "function f(a, c) { var i = 0; while (i < 3) { a[i + c](); ++i; } }",
            "f",
            None,
        ),
        (
            "plus two parameters",
            "function f(a, c, i) { return a[c + i]; }",
            "f",
            Some(&any),
        ),
        (
            "counter given a string",
            "function f(a, c) { let i = 0; i = 'get'; return a[c + i]; }",
            "f",
            Some(&any),
        ),
        (
            "counter declared with a string",
            "function f(a, c) { let i = 'get'; return a[c + i]; }",
            "f",
            Some(&any),
        ),
        (
            "counter appended to",
            "function f(a, c, s) { let i = 0; i += s; return a[c + i]; }",
            "f",
            Some(&any),
        ),
        (
            "counter given a string in a closure",
            "function f(a, c, xs) { let i = 0; xs.forEach((x) => { i = x; }); return a[c + i]; }",
            "f",
            Some(&any),
        ),
        (
            "counter destructured into",
            "function f(a, c, xs) { let i = 0; [i] = xs; return a[c + i]; }",
            "f",
            Some(&any),
        ),
        (
            "counter of a `for in`",
            "function f(a, c, o) { let i = 0; for (i in o) {} return a[c + i]; }",
            "f",
            Some(&any),
        ),
        (
            "`var` without a number redeclares a parameter",
            "function f(a, c, i) { var i; return a[c + i]; }",
            "f",
            Some(&any),
        ),
        (
            "`var` counter given a string elsewhere in the function",
            "function f(a, c) { if (c) { var i = 'get'; } for (var i = 0; i < 3; i++) { a[c + i](); } }",
            "f",
            Some(&any),
        ),
        (
            "counter of another block",
            "function f(a, c, i) { { let i = 0; } return a[c + i]; }",
            "f",
            Some(&any),
        ),
        (
            "counter of the outer function",
            "function f(a, c, xs) { let i = 0; return xs.map((x) => a[c + i]); }",
            "f",
            Some(&any),
        ),
        (
            "only counted",
            "function f(o) { return Object.getOwnPropertyNames(o).length; }",
            "f",
            None,
        ),
    ];
    for (what, src, symbol, want) in cases {
        let scan = scan_file(Language::JavaScript, src).expect("parses");
        let sym = scan
            .symbols
            .iter()
            .find(|s| s.name == *symbol)
            .unwrap_or_else(|| panic!("{what}: no {symbol} in {:?}", scan.symbols));
        let got = sym.strs.iter().find(|s| s.starts_with(ANY_MEMBER));
        assert_eq!(got, *want, "{what}: {:?}", sym.strs);
    }
    let imported = scan_file(
        Language::JavaScript,
        "import { norm } from './norm.js';\nfunction f(o, u) { return o[norm(u)]; }",
    )
    .expect("parses");
    assert_eq!(
        imported.deferred_keys,
        [DeferredKey {
            symbol: "f".into(),
            callees: vec!["norm".into()],
            class: None,
        }]
    );
    // TypeScript: a cast of literals is still literals.
    let scan = scan_file(
        Language::TypeScript,
        "function norm(u: string): string {\n  const n = { h: 'hours' }[u];\n  return n as string;\n}\nexport function f(o: any, u: string) { return o[norm(u)!]; }\n",
    )
    .expect("parses");
    let f = scan.symbols.iter().find(|s| s.name == "f").expect("f");
    assert!(
        !f.strs.iter().any(|s| s.starts_with(ANY_MEMBER)),
        "{:?}",
        f.strs
    );
    // `with` is sloppy-mode JavaScript only.
    let scan = scan_file(
        Language::JavaScript,
        "function f(o) { with (o) { run(); } }",
    )
    .expect("parses");
    assert!(scan.symbols[0].strs.contains(&any), "{:?}", scan.symbols);
}

#[test]
fn literal_function_evidence_includes_uncalled_exports() {
    let cases: &[(&str, Language, &str, bool)] = &[
        (
            "exported and never called locally",
            Language::TypeScript,
            "export function norm(u: string): string { return u ? 'hours' : 'minutes'; }",
            true,
        ),
        (
            "private functions are local evidence only, not export evidence",
            Language::JavaScript,
            "function norm(u) { return 'hours'; }",
            false,
        ),
        (
            "nonliteral return",
            Language::JavaScript,
            "export function norm(u) { return u.toLowerCase(); }",
            false,
        ),
        (
            "async",
            Language::JavaScript,
            "export async function norm(u) { return 'hours'; }",
            false,
        ),
        (
            "generator",
            Language::JavaScript,
            "export function *norm(u) { yield 'hours'; }",
            false,
        ),
        (
            "shadowed",
            Language::JavaScript,
            "export function norm(u) { return 'hours'; }\nfunction f(norm) { return norm(); }",
            false,
        ),
        (
            "reassigned",
            Language::JavaScript,
            "export function norm(u) { return 'hours'; }\nnorm = (u) => u;",
            false,
        ),
    ];
    for (what, lang, src, proven) in cases {
        let scan = scan_file(*lang, src).expect("parses");
        assert_eq!(
            scan.literal_functions.iter().any(|f| f == "norm"),
            *proven,
            "{what}: {:?}",
            scan.literal_functions
        );
    }
}

#[test]
fn imported_literal_key_calls_are_deferred_with_their_owner() {
    let js = Language::JavaScript;
    let ts = Language::TypeScript;
    // `(what, language, source, owning symbol, deferred callees and own class,
    // whether the symbol also has an immediate wildcard)`.
    type Case<'a> = (
        &'a str,
        Language,
        &'a str,
        &'a str,
        Option<(&'a [&'a str], Option<&'a str>)>,
        bool,
    );
    let cases: &[Case] = &[
        (
            "direct value import",
            js,
            "import { norm } from './util.js';\nexport function f(o, u) { return o[norm(u)]; }",
            "f",
            Some((&["norm"], None)),
            false,
        ),
        (
            "numeric operand can concatenate a helper result",
            js,
            "import { norm } from './util.js';\nfunction f(o) { return o[norm() + 1]; }",
            "f",
            None,
            true,
        ),
        (
            "other branch contains an escaped string",
            js,
            r"import { norm } from './util.js';
function f(o, flag) { return o[flag ? norm() : '\u0064ays']; }",
            "f",
            None,
            true,
        ),
        (
            "other branch forwards a built key",
            js,
            "import { norm } from './util.js';\nfunction f(o, flag) { const k = 'da' + 'ys'; return o[flag ? norm() : k]; }",
            "f",
            None,
            true,
        ),
        (
            "computed destructuring forwards a built key",
            js,
            "import { norm } from './util.js';\nfunction f(o, flag) { const k = 'da' + 'ys'; const { [flag ? k : norm()]: v } = o; return v; }",
            "f",
            None,
            true,
        ),
        (
            "escaped reference lacks a graph edge to the local function",
            js,
            r"function norm() { return 'hours'; }
function f(o) { return o[\u006eorm()]; }",
            "f",
            None,
            true,
        ),
        (
            "TypeScript alias",
            ts,
            "import { normalizeUnit as norm } from './util.js';\nexport function f(o: any, u: string) { return o[norm(u)]; }",
            "f",
            Some((&["norm"], None)),
            false,
        ),
        (
            "computed destructuring",
            js,
            "import { norm } from './util.js';\nfunction f(o, u) { const { [norm(u)]: value } = o; return value; }",
            "f",
            Some((&["norm"], None)),
            false,
        ),
        (
            "own class",
            js,
            "import { norm } from './util.js';\nclass C { value(u) { return this[norm(u)]; } get hours() { return 1; } }",
            "C.value",
            Some((&["norm"], Some("C"))),
            false,
        ),
        (
            "every compound branch is imported or local",
            ts,
            "import { norm } from './a.js';\nimport { unitKey } from './b.js';\nfunction local() { return 'hours'; }\nexport function f(o: any, u: string, flag: boolean) { return o[flag ? norm(u) : (local() || unitKey(u))]; }",
            "f",
            Some((&["norm", "unitKey"], None)),
            false,
        ),
        (
            "parameter shadows the import",
            js,
            "import { norm } from './util.js';\nfunction f(o, u, norm) { return o[norm(u)]; }",
            "f",
            None,
            true,
        ),
        (
            "Unicode-escaped parameter shadows the import",
            js,
            r"import { norm } from './util.js';
function f(o, u, \u006eorm) { return o[norm(u)]; }",
            "f",
            None,
            true,
        ),
        (
            "optional call",
            js,
            "import { norm } from './util.js';\nfunction f(o, u) { return o[norm?.(u)]; }",
            "f",
            None,
            true,
        ),
        (
            "type-only import",
            ts,
            "import type { norm } from './util.js';\nfunction f(o: any, u: string) { return o[norm(u)]; }",
            "f",
            None,
            true,
        ),
        (
            "inline type-only import",
            ts,
            "import { type norm } from './util.js';\nfunction f(o: any, u: string) { return o[norm(u)]; }",
            "f",
            None,
            true,
        ),
        (
            "namespace receiver is unsupported",
            js,
            "import * as util from './util.js';\nfunction f(o, u) { return o[util.norm(u)]; }",
            "f",
            None,
            true,
        ),
        (
            "one dynamic compound branch",
            js,
            "import { norm } from './util.js';\nfunction f(o, u, flag) { return o[flag ? norm(u) : u.toLowerCase()]; }",
            "f",
            None,
            true,
        ),
        (
            "proven and dynamic lookups in one method",
            js,
            "import { norm } from './util.js';\nfunction f(o, u, k) { const one = o[norm(u)]; return one + o[k.toLowerCase()]; }",
            "f",
            Some((&["norm"], None)),
            true,
        ),
    ];
    for (what, lang, src, symbol, deferred, any) in cases {
        let scan = scan_file(*lang, src).expect("parses");
        let expected = deferred.map(|(callees, class)| DeferredKey {
            symbol: symbol.to_string(),
            callees: callees.iter().map(|s| s.to_string()).collect(),
            class: class.map(str::to_string),
        });
        assert_eq!(
            scan.deferred_keys,
            expected.into_iter().collect::<Vec<_>>(),
            "{what}"
        );
        let sym = scan
            .symbols
            .iter()
            .find(|s| s.name == *symbol)
            .unwrap_or_else(|| panic!("{what}: no {symbol}"));
        assert_eq!(
            sym.strs.iter().any(|s| s.starts_with(ANY_MEMBER)),
            *any,
            "{what}: {:?}",
            sym.strs
        );
    }
}

/// The `ts-members` fixture: two classes using each other through a
/// barrel (luxon's `DateTime` and `Duration`), a base from outside the
/// repo, a TypeScript family with an abstract method and overloads.
#[test]
fn a_method_reaches_only_tests_that_name_it_and_reach_its_class() {
    let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/ts-members");
    let map = TestMap::build(&dir, None).expect("fixture builds");
    let t = |names: &[&str]| -> Vec<String> {
        let mut out: Vec<String> = names
            .iter()
            .map(|n| match *n {
                "add" | "scale" => format!("tests/{n}.test.ts"),
                _ => format!("tests/{n}.test.js"),
            })
            .collect();
        out.sort_unstable();
        out
    };
    // Every test reaching `DateTime`: `get` through `Duration.plusTo`
    // (`Duration.get` may call any `Duration` member).
    let date_time = t(&["built", "get", "human", "iso", "string"]);
    let cases: &[(&str, &str, Vec<String>)] = &[
        // Only the test calling `diff`, and `callBuilt`'s caller, which
        // may call any member of what it reaches.
        ("src/datetime.js", "DateTime.diff", t(&["built", "human"])),
        // `toString` (a protocol name, so part of the class) calls
        // `toISO`: every test reaching `DateTime`, through the barrel.
        ("src/datetime.js", "DateTime.toISO", date_time.clone()),
        ("src/util.js", "fmt", date_time.clone()),
        ("src/datetime.js", "DateTime", date_time.clone()),
        ("src/datetime.js", "DateTime.fromMillis", date_time),
        // `this[key()]` in `Duration.get`: it may call every `Duration` member.
        ("src/duration.js", "Duration.plusTo", t(&["built", "get"])),
        (
            "src/duration.js",
            "Duration.toHuman",
            t(&["built", "get", "human"]),
        ),
        ("src/util.js", "pad", t(&["built", "get", "human", "scale"])),
        // A getter is mentioned by its name.
        (
            "src/duration.js",
            "Duration.get hours",
            t(&["built", "get", "human"]),
        ),
        // A string names a member (`vi.spyOn(d, 'span')`).
        (
            "src/duration.js",
            "Duration.span",
            t(&["built", "get", "spy"]),
        ),
        ("src/util.js", "span", t(&["built", "get", "spy"])),
        ("src/duration.js", "Duration.get", t(&["built", "get"])),
        (
            "src/duration.js",
            "Duration",
            t(&["built", "get", "human", "spy"]),
        ),
        // A base from outside the repo calls methods by name: the class
        // stays whole.
        ("src/widget.js", "Widget.render", t(&["widget"])),
        ("src/util.js", "widgetHelper", t(&["widget"])),
        // A TypeScript family: `describe` calls `this.kind()`, an
        // override; overloads are one member.
        ("src/money.ts", "Money.add", t(&["add"])),
        ("src/money.ts", "Money.scale", t(&["scale"])),
        ("src/money.ts", "Money.kind", t(&["scale"])),
        ("src/money.ts", "Base.kind", t(&["scale"])),
        ("src/money.ts", "Base.describe", t(&["scale"])),
        ("src/money.ts", "Money", t(&["add", "scale"])),
        // Names `toISO` and `toHuman` but reaches no class.
        ("src/util.js", "plainHelper", t(&["scale", "unrelated"])),
    ];
    for (path, entity, want) in cases {
        let sel = map.affected(&[ChangedEntity::entity(*path, *entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
        assert_eq!(&got, want, "{path}::{entity}");
    }
}

/// A variable key that may hold a name built by concatenation or a
/// template elsewhere in the file mentions every member (bead yonk-liyg).
#[test]
fn variable_keys_holding_built_names_mention_every_member() {
    let any = ANY_MEMBER.to_string();
    // (what, source, symbol, whether its mentions hold `*`)
    let cases: &[(&str, &str, &str, bool)] = &[
        (
            "Luxon macro lookup on a private format table",
            "import * as Formats from './formats.js';
             const macroTokenToFormatOpts = { D: Formats.DATE_SHORT };
             export default class Formatter {
               static macroTokenToFormatOpts(token) { return macroTokenToFormatOpts[token]; }
             }
             function format(n) { return Formatter.macroTokenToFormatOpts('D' + n); }",
            "Formatter.macroTokenToFormatOpts",
            false,
        ),
        (
            "table with inherited members",
            "const table = { __proto__: new C() }; function f(n) { const k = 'get' + n; return table[k]; }",
            "f",
            true,
        ),
        (
            "getter can leak its receiver",
            "const table = { get D() { return this; } }; function f(n) { const k = 'get' + n; return table[k]; }",
            "f",
            true,
        ),
        (
            "table that escapes",
            "const table = { D: opts }; mutate(table); function f(n) { const k = 'get' + n; return table[k]; }",
            "f",
            true,
        ),
        (
            "Luxon: a same-named ordinal in another function cannot escape a comparison",
            "function weekToGregorian(a,b) { let ordinal = a + b; return ordinal; }
             function uncomputeOrdinal(table, ordinal) {
               const month0 = table.findIndex(i => i < ordinal);
               return table[month0];
             }",
            "uncomputeOrdinal",
            false,
        ),
        (
            "a logical operator can return the computed operand through a callback",
            "function f(table, n) {
               const key = 'get' + n;
               const result = table.pick(i => i && key);
               return table[result];
             }",
            "f",
            true,
        ),
        (
            "built into a local",
            "function f(o, n) { const k = 'get' + n; return o[k](); }",
            "f",
            true,
        ),
        (
            "built into a module variable",
            "const k = `${unit}s`;\nfunction f(o) { return o[k]; }",
            "f",
            true,
        ),
        (
            "appended to",
            "function f(o, n) { let k = n; k += 's'; return o[k]; }",
            "f",
            true,
        ),
        (
            "through a variable that holds a built name",
            "function f(o, n) { const a = n + 'x'; const k = a; return o[k]; }",
            "f",
            true,
        ),
        (
            "built by a caller",
            "function get(o, k) { return o[k](); }\nfunction f(o, u) { return get(o, 'to' + u); }",
            "get",
            true,
        ),
        (
            "templated by a caller",
            "function get(o, k) { return o[k](); }\nfunction f(o, u) { return get(o, `to${u}`); }",
            "get",
            true,
        ),
        (
            "built by a caller of a caller",
            "function get(o, k) { return o[k](); }\nfunction mid(o, k) { return get(o, k); }\nfunction f(o, u) { return mid(o, 'to' + u); }",
            "get",
            true,
        ),
        (
            "caller passes a variable it built",
            "function get(o, k) { return o[k](); }\nfunction f(o, u) { const n = 'to' + u; return get(o, n); }",
            "get",
            true,
        ),
        (
            "arrow function in a const, a default parameter",
            "const get = (o, k = 'a') => o[k];\nfunction f(o, u) { return get(o, u.concat('s')); }",
            "get",
            true,
        ),
        (
            "TypeScript-style method called through a receiver",
            "class C { get(k) { return this[k]; } n() {} }\nfunction f(c, u) { return c.get('a' + u); }",
            "C.get",
            true,
        ),
        (
            "a spread argument may hold anything",
            "function get(o, k) { return o[k](); }\nfunction f(args) { return get(...args); }",
            "get",
            true,
        ),
        (
            "callers pass literals",
            "function get(o, k) { return o[k](); }\nfunction f(o) { return get(o, 'toISO'); }",
            "get",
            false,
        ),
        (
            "callers pass a variable",
            "function get(o, k) { return o[k](); }\nfunction f(o, u) { return get(o, u); }",
            "get",
            false,
        ),
        (
            "a built name at another position",
            "function get(o, k, s) { return o[k](s); }\nfunction f(o) { return get(o, 'toISO', 'a' + o); }",
            "get",
            false,
        ),
        (
            "arithmetic on an index",
            "function f(a) { let i = 0; i += 1; const j = i + 1; return a[i] + a[j]; }",
            "f",
            false,
        ),
        (
            "ordinary call",
            "const api = { call(o,k) { return o[k](); } }; function f(o,u) { return api.call(o,'to'+u); }",
            "api",
            true,
        ),
        (
            "ordinary apply",
            "const api = { apply(o,k) { return o[k](); } }; function f(o,u) { return api.apply(o,'to'+u); }",
            "api",
            true,
        ),
        (
            "ordinary bind",
            "const api = { bind(o,k) { return o[k](); } }; function f(o,u) { return api.bind(o,'to'+u); }",
            "api",
            true,
        ),
        (
            "spread includes this",
            "function get(o,x,k) { return o[k](); } function f(o,u) { return get.call(...[null,o,0,'to'+u]); }",
            "get",
            true,
        ),
        (
            "hole in apply array",
            "function get(o,x,k) { return o[k](); } function f(o,u) { return get.apply(null,[o, , 'to'+u]); }",
            "get",
            true,
        ),
        (
            "spread includes apply receiver",
            "function get(o,x,k) { return o[k](); } function f(o,u) { return get.apply(...[null,[o,0,'to'+u]]); }",
            "get",
            true,
        ),
        (
            "spread supplies apply array",
            "function get(o,x,k) { return o[k](); } function f(o,u) { return get.apply(null,...[[o,0,'to'+u]]); }",
            "get",
            true,
        ),
        (
            "trailing comma is not a hole",
            "function get(o,x,k) { return o[k](); } function f(o,u) { return get.apply(null,[o,0,'toISO',]); }",
            "get",
            false,
        ),
        (
            "inline built key",
            "function f(o,u) {return o[({key:'to'+u}).key]();}",
            "f",
            true,
        ),
        (
            "inline literal",
            "function f(o,u) {return o[({key:'toISO'}).key]();}",
            "f",
            false,
        ),
        (
            "arrow result",
            "function f(o,u) {return [u].map(x=>'to'+x).map(k=>o[k]());}",
            "f",
            true,
        ),
        (
            "block result",
            "function f(o,u) {return [u].map(x=>{return 'to'+x;}).map(k=>o[k]());}",
            "f",
            true,
        ),
        (
            "object result",
            "function f(o,u) {return [u].map(x=>({key:'to'+x})).map(p=>o[p.key]());}",
            "f",
            true,
        ),
        (
            "literal result",
            "function f(o,u) {return [u].map(x=>'toISO').map(k=>o[k]());}",
            "f",
            false,
        ),
        (
            "ignore nested returns",
            "function f(o,u) {return [u].map(function(x){function nested(){return 'to'+x;} return 'toISO';}).map(k=>o[k]());}",
            "f",
            false,
        ),
        (
            "assigned callback",
            "const mk=x=>'to'+x; function f(o,u) {return [u].map(mk).map(k=>o[k]());}",
            "f",
            true,
        ),
        (
            "called with .call",
            "function get(o, k) { return o[k](); }\nfunction f(o, u, args) { return get.call(null, o, 'to'+u); }",
            "get",
            true,
        ),
        (
            "called with .apply",
            "function get(o, k) { return o[k](); }\nfunction f(o, u, args) { return get.apply(null, [o, 'to'+u]); }",
            "get",
            true,
        ),
        (
            "applied with an unknown array",
            "function get(o, k) { return o[k](); }\nfunction f(o, u, args) { return get.apply(null, args); }",
            "get",
            true,
        ),
        (
            "bound",
            "function get(o, k) { return o[k](); }\nfunction f(o, u, args) { return get.bind(null, o); }",
            "get",
            true,
        ),
        (
            "a built name in an array mapped by an anonymous callback",
            "function f(o, u) { return ['to' + u].map((k) => o[k]); }",
            "f",
            true,
        ),
        (
            "a named callback given a built array",
            "function cb(k) { return o[k](); } function f(o,u,e) { return ['to'+u].map(cb); }",
            "cb",
            true,
        ),
        (
            "a named callback given literals",
            "function cb(k) { return o[k](); } function f(o,u,e) { return ['a','b'].map(cb); }",
            "cb",
            false,
        ),
        (
            "a named callback in parentheses",
            "function cb(k) { return o[k](); } function f(o,u,e) { return ['to'+u].map((cb)); }",
            "cb",
            true,
        ),
        (
            "a named callback also called directly",
            "function cb(k) { return o[k](); } function f(o,u,e) { cb('x'); return ['to'+u].map(cb); }",
            "cb",
            true,
        ),
        (
            "a named callback as a listener",
            "function cb(k) { return o[k](); } function f(o,u,e) { const n='to'+u; e.on(n,cb); }",
            "cb",
            true,
        ),
        (
            "a named callback as a listener with a literal",
            "function cb(k) { return o[k](); } function f(o,u,e) { e.on('x',cb); }",
            "cb",
            false,
        ),
        (
            "a named callback of reduce",
            "function step(o,k) { return o[k](); } function f(o,u,e) { return ['to'+u].reduce(step,o); }",
            "step",
            true,
        ),
        (
            "a built name pushed to an array",
            "function f(o, u) { const ks = []; ks.push('a' + u); return ks.forEach((k) => o[k]); }",
            "f",
            true,
        ),
        (
            "an array passed to a function mapping it",
            "function f(o, ks) { return ks.map((k) => o[k]); }\nfunction g(o, u) { return f(o, ['to' + u]); }",
            "f",
            true,
        ),
        (
            "an IIFE",
            "function f(o, u) { return ((k) => o[k])('a' + u); }",
            "f",
            true,
        ),
        (
            "an iterator function given a built array",
            "function f(o, u) { return each(['a' + u], (k) => o[k]); }",
            "f",
            true,
        ),
        (
            "a name in an object",
            "function get(o, opts) { return o[opts.key](); }\nfunction f(o, u) { return get(o, { key: 'to' + u }); }",
            "get",
            true,
        ),
        (
            "a name in a local object",
            "function f(o, u) { const m = { k: 'to' + u }; return o[m.k]; }",
            "f",
            true,
        ),
        (
            "literals in an array",
            "function f(o) { return ['a', 'b'].map((k) => o[k]); }",
            "f",
            false,
        ),
        (
            "literals in an object",
            "function get(o, opts) { return o[opts.key](); }\nfunction f(o) { return get(o, { key: 'toISO' }); }",
            "get",
            false,
        ),
        (
            "called with literals through .call",
            "function get(o, k) { return o[k](); }\nfunction f(o) { return get.call(null, o, 'toISO'); }",
            "get",
            false,
        ),
        (
            "an anonymous callback",
            "function f(o, ks) { return ks.map((k) => o[k]); }",
            "f",
            false,
        ),
    ];
    for (what, src, symbol, want) in cases {
        let scan = scan_file(Language::JavaScript, src).expect("parses");
        let sym = scan
            .symbols
            .iter()
            .find(|s| s.name == *symbol)
            .unwrap_or_else(|| panic!("{what}: no {symbol} in {:?}", scan.symbols));
        assert_eq!(sym.strs.contains(&any), *want, "{what}: {:?}", sym.strs);
    }
    // TypeScript parameters, `this` included.
    for src in [
        "function get(this: Window, o: any, k?: string) { return o[k](); }\nfunction f(o: any, u: string) { return get.call(window, o, 'to' + u); }",
        "function get(this: Window, o: any, k?: string) { return o[k](); }\nfunction f(o: any, u: string) { return get.call(window, o, 'to' + u) || get(o, `to${u}`); }",
        "function get(o:any,u:string){const k=('to'+u) as string;return o[k]();}",
        "function get(o:any,u:string){const k=({key:'to'+u}) satisfies object;return o[k.key]();}",
    ] {
        let scan = scan_file(Language::TypeScript, src).expect("parses");
        assert!(
            scan.symbols
                .iter()
                .any(|s| s.name == "get" && s.strs.contains(&any)),
            "{:?}",
            scan.symbols
        );
    }
}

#[test]
fn imported_calls_preserve_wrapped_parameters() {
    for arg in ["(k)", "(k as string)!", "<string>k", "k satisfies string"] {
        let src = format!("import {{ relayed }} from './lookup'; export function relay(o:any,k:string) {{return relayed(o,{arg});}}");
        let scan = scan_file(Language::TypeScript, &src).expect("parses");
        assert!(
            scan.imported_calls.iter().any(|call| call.name == "relayed"
                && call.via.iter().any(|via| via.index == Some(1)
                    && via
                        .entries
                        .iter()
                        .any(|e| e.name == "relay" && e.index == Some(1)))),
            "{arg}: {:?}",
            scan.imported_calls
        );
    }
}

/// The `ts-forward` fixture: a lookup by a parameter (`call(o, key)`)
/// whose caller in another file builds the name (`call(d, 'to' + unit)`)
/// reaches every member; one whose callers pass literals (`pick`) only
/// what they name (bead yonk-liyg).
#[test]
fn a_name_built_in_another_file_reaches_every_member() {
    let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/ts-forward");
    let map = TestMap::build(&dir, None).expect("fixture builds");
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "src/duration.js",
            "Duration.toHours",
            &["apply", "each", "hours", "human", "relay", "wrap"],
        ),
        (
            "src/duration.js",
            "Duration.toDays",
            &["apply", "each", "human", "pick", "relay", "wrap"],
        ),
        ("src/lookup.js", "pick", &["pick"]),
    ];
    for (path, entity, want) in cases {
        let sel = map.affected(&[ChangedEntity::entity(*path, *entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
        let want: Vec<String> = want.iter().map(|t| format!("tests/{t}.test.js")).collect();
        assert_eq!(got, want, "{path}::{entity}");
    }
}

/// The `ts-literal-keys` fixture (bead yonk-kh18): luxon's `Duration.get`
/// looks a member up by `this[Duration.normalizeUnit(unit)]`, and
/// `normalizeUnit` returns only string literals, so `get` reaches only the
/// members those name (`pick` likewise through a top-level `unitKey`); `lookup`'s key function may return a built name,
/// so it still reaches every member.
#[test]
fn a_key_function_of_literals_reaches_only_the_members_it_names() {
    let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/ts-literal-keys");
    let map = TestMap::build(&dir, None).expect("fixture builds");
    let t = |names: &[&str]| -> Vec<String> {
        names.iter().map(|n| format!("tests/{n}.test.js")).collect()
    };
    let cases: &[(&str, Vec<String>)] = &[
        // Named by `unitKey` only: not `get`'s test.
        ("Duration.get days", t(&["human", "lookup", "pick"])),
        ("Duration.toHuman", t(&["human", "lookup"])),
        // Named by `normalizeUnit`: `get`'s test, through it, not `pick`'s.
        ("Duration.get hours", t(&["get", "lookup"])),
        ("Duration.get minutes", t(&["get", "lookup"])),
        // `lookup` may call any member.
        ("Duration.normalizeUnit", t(&["get", "lookup"])),
        ("Duration.get", t(&["get", "lookup"])),
        ("Duration.loose", t(&["lookup"])),
        ("unitKey", t(&["lookup", "pick"])),
    ];
    for (entity, want) in cases {
        let sel = map.affected(&[ChangedEntity::entity("src/duration.js", *entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
        assert_eq!(&got, want, "{entity}");
    }
}

#[test]
fn const_table_reaches_only_the_members_it_names() {
    let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/ts-const-table");
    let map = TestMap::build(&dir, None).expect("fixture builds");
    for (entity, test) in [
        ("Duration.get hours", "get"),
        ("Duration.get minutes", "get"),
        ("Duration.get days", "human"),
        ("Duration.toHuman", "human"),
        ("Duration.normalizeUnit", "get"),
        ("UNITS", "get"),
    ] {
        let sel = map.affected(&[ChangedEntity::entity("src/duration.js", entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
        assert_eq!(got, [format!("tests/{test}.test.js")], "{entity}");
    }
}

/// Imported literal-returning key functions resolve through direct imports,
/// aliases and a barrel. A dynamic sibling lookup keeps its owner wide.
#[test]
fn imported_key_functions_reach_only_the_members_they_name() {
    let dir =
        crate::test_support::manifest_dir().join("src/verify/fixtures/ts-imported-literal-keys");
    let map = TestMap::build(&dir, None).expect("fixture builds");
    let t = |names: &[&str]| -> Vec<String> {
        let mut out: Vec<String> = names.iter().map(|n| format!("tests/{n}.test.ts")).collect();
        out.sort_unstable();
        out
    };
    let proven = t(&["alias", "destructure", "direct", "mixed", "viaBarrel"]);
    let cases: &[(&str, &str, Vec<String>)] = &[
        // normalizeUnit returns hours/minutes, never days. `mixed` also has a
        // dynamic lookup, so it remains selected for every member.
        ("src/duration.ts", "Duration.get hours", proven.clone()),
        ("src/duration.ts", "Duration.get minutes", proven.clone()),
        (
            "src/duration.ts",
            "Duration.get days",
            t(&["mixed", "unrelated"]),
        ),
        // Editing the literal helper reaches every caller, whichever import
        // spelling it uses, but not the unrelated toHuman test.
        ("src/util.ts", "normalizeUnit", proven),
        // Ordinary caller dependencies are retained as well.
        ("src/direct.ts", "direct", t(&["direct"])),
        ("src/alias.ts", "aliased", t(&["alias"])),
        ("src/via_barrel.ts", "viaBarrel", t(&["viaBarrel"])),
    ];
    for (path, entity, want) in cases {
        let sel = map.affected(&[ChangedEntity::entity(*path, *entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
        assert_eq!(&got, want, "{path}::{entity}");
    }
}

/// `this.name` in a method of a top-level class, and a method's own name,
/// name a member of that class's lineage (bead yonk-j2rm): only such
/// mentions, in methods whose
/// `this` is the instance, of a class whose prototype the file leaves
/// alone, go to [`Symbol::this_refs`](super::super::scan::Symbol::this_refs).
#[test]
fn this_member_mentions_name_their_class() {
    // (what, source, symbol, its `this_refs`)
    let cases: &[(&str, &str, &str, &[&str])] = &[
        (
            "a method calling a sibling",
            "class C { a() { return this.b(); } b() {} }",
            "C.a",
            &["C.a", "C.b"],
        ),
        (
            "a protocol method, part of the class",
            "class C { toJSON() { return this.toISO(); } toISO() {} }",
            "C",
            &["C.toISO", "C.toJSON"],
        ),
        (
            "an arrow function keeps `this`",
            "class C { a(xs) { return xs.map(() => this.b()); } b() {} }",
            "C.a",
            &["C.a", "C.b"],
        ),
        (
            "exported, a static method",
            "export class C { static a() { return this.b(); } static b() {} }",
            "C.a",
            &["C.a", "C.b"],
        ),
        (
            "also named another way",
            "class C { a(o) { return this.b() + o.b(); } b() {} }",
            "C.a",
            &["C.a"],
        ),
        (
            "also named by a bare identifier",
            "class C { a() { const { b } = this; return this.b() + b; } b() {} }",
            "C.a",
            &["C.a"],
        ),
        (
            "a plain function binds its own `this`",
            "class C { a(xs) { return xs.map(function () { return this.b(); }); } b() {} }",
            "C.a",
            &["C.a"],
        ),
        (
            "an object literal's method",
            "class C { a() { return { f() { return this.b(); } }; } b() {} }",
            "C.a",
            &["C.a"],
        ),
        (
            "a class expression",
            "const C = class { a() { return this.b(); } b() {} };",
            "C",
            &[],
        ),
        (
            "a nested class",
            "function f() { return class D { a() { return this.b(); } }; }",
            "f",
            &[],
        ),
        (
            "the file touches its prototype",
            "class C { a() { return this.b(); } b() {} }\nC.prototype.x = 1;",
            "C.a",
            &[],
        ),
        (
            "a computed or private name",
            "class C { #p() {} a() { return this['b']() + this.#p(); } b() {} }",
            "C.a",
            &["C.a"],
        ),
    ];
    for (what, src, symbol, want) in cases {
        let scan = scan_file(Language::JavaScript, src).expect("parses");
        let sym = scan
            .symbols
            .iter()
            .find(|s| s.name == *symbol)
            .unwrap_or_else(|| panic!("{what}: no {symbol} in {:?}", scan.symbols));
        assert_eq!(sym.this_refs, *want, "{what}");
        // The plain mention is kept for everything else that reads refs.
        for w in want.iter() {
            let name = w.split_once('.').expect("Class.name").1;
            assert!(sym.refs.iter().any(|r| r == name), "{what}: {:?}", sym.refs);
        }
    }
    // TypeScript: a field initializer's `this` is the instance, but the
    // field is no method: left to the plain mention.
    let scan = scan_file(
        Language::TypeScript,
        "class C { f = () => this.b(); a(): number { return this.b(); } b(): number { return 1; } }",
    )
    .expect("parses");
    let refs = |name: &str| -> Vec<String> {
        scan.symbols
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.this_refs.clone())
            .unwrap_or_default()
    };
    assert_eq!(refs("C.a"), ["C.a", "C.b"]);
    assert!(refs("C").is_empty(), "{:?}", scan.symbols);
}

/// The `ts-this-members` fixture (bead yonk-j2rm): luxon's
/// `DateTime.toJSON` calls `this.toISO()`, which is `DateTime.toISO`, not
/// `Duration.toISO`, though the test reaches both classes; `this.m()` in
/// a family reaches the bases' and subclasses' `m`; a `this` that may be
/// another object keeps reaching every reached class's `m`.
#[test]
fn this_member_calls_reach_only_their_class_lineage() {
    let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/ts-this-members");
    let map = TestMap::build(&dir, None).expect("fixture builds");
    let t = |names: &[&str]| -> Vec<String> {
        names.iter().map(|n| format!("tests/{n}.test.js")).collect()
    };
    let cases: &[(&str, &str, Vec<String>)] = &[
        // Not `json`, which reaches `Duration` but calls only `DateTime`'s.
        ("src/duration.js", "Duration.toISO", t(&["iso"])),
        ("src/duration.js", "Duration.toHuman", t(&["json"])),
        ("src/datetime.js", "DateTime.toISO", t(&["json"])),
        // `describe`'s `this.area()`: the subclasses' overrides and the
        // base's own, not `Other.area`'s (which `square` also reaches),
        // except where `this` may be anything: a plain function in `each`,
        // a class whose prototype is touched, a class that stays whole.
        ("src/shapes.js", "Square.area", t(&["each", "square"])),
        ("src/shapes.js", "Circle.area", t(&["each", "square"])),
        ("src/shapes.js", "Shape.area", t(&["each", "square"])),
        (
            "src/shapes.js",
            "Other.area",
            t(&["each", "legacy", "widget"]),
        ),
        // `Square.label`'s `this.name()` is inherited from `Shape`.
        ("src/shapes.js", "Shape.name", t(&["label", "square"])),
    ];
    for (path, entity, want) in cases {
        let sel = map.affected(&[ChangedEntity::entity(*path, *entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
        assert_eq!(&got, want, "{path}::{entity}");
    }
}

/// `inst.name` on a `const inst` of the same function holding a new
/// instance of a top-level class `C` (`new C(...)`, or a static factory
/// of `C` that only returns `new C(...)` / `new this(...)`) names a member
/// of `C`'s lineage, like `this.name` (bead yonk-88k3). Anything that may
/// bind `inst` or `C` to something else keeps the plain mention.
#[test]
fn local_receiver_mentions_name_their_class() {
    let js = Language::JavaScript;
    let ts = Language::TypeScript;
    // (what, language, source, symbol, its `this_refs`)
    let cases: &[(&str, Language, &str, &str, &[&str])] = &[
        (
            "`new C()` in a static method",
            js,
            "class C { static a() { const i = new C(); return i.b(); } b() {} }",
            "C.a",
            &["C.a", "C.b"],
        ),
        (
            "`new C()` in a top-level function",
            js,
            "class C { b() {} }\nfunction f() { const i = new C(1); return i.b(); }",
            "f",
            &["C.b"],
        ),
        (
            "an arrow function in between keeps the binding",
            js,
            "class C { b() {} }\nfunction f(xs) { const i = new C(); return xs.map((x) => i.b(x)); }",
            "f",
            &["C.b"],
        ),
        (
            "a static factory returning `new this()`",
            js,
            "class C { static make() { return new this(); } b() {} }\nfunction f() { const i = C.make(); return i.b(); }",
            "f",
            &["C.b"],
        ),
        (
            "a static factory returning `new C()` on every path",
            js,
            "class C { static make(x) { if (x) { return new C(x); } return new C(0); } b() {} }\nfunction f() { const i = C.make(1); return i.b(); }",
            "f",
            &["C.b"],
        ),
        (
            "a factory that may return something else",
            js,
            "class C { static make(x) { if (x) return {}; return new C(); } b() {} }\nfunction f() { const i = C.make(1); return i.b(); }",
            "f",
            &[],
        ),
        (
            "a factory's nested function returns don't count, the method has none",
            js,
            "class C { static make() { const g = () => { return new C(); }; g(); } b() {} }\nfunction f() { const i = C.make(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "an async factory returns a promise",
            js,
            "class C { static async make() { return new C(); } b() {} }\nfunction f() { const i = C.make(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "an instance method is no factory",
            js,
            "class C { make() { return new C(); } b() {} }\nfunction f() { const i = C.make(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "`let` may be reassigned",
            js,
            "class C { b() {} }\nfunction f() { let i = new C(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "an arrow parameter shadows the receiver",
            js,
            "class C { b() {} }\nfunction f(xs) { const i = new C(); return xs.map((i) => i.b()); }",
            "f",
            &[],
        ),
        (
            "an inner block declares it again",
            js,
            "class C { b() {} }\nfunction f(o) { const i = new C(); { const i = o; return i.b(); } }",
            "f",
            &[],
        ),
        (
            "an inner receiver does not capture an outer access",
            js,
            "class C { b() {} }\nclass D { b() {} }\nfunction f() { const i = new D(); { const i = new C(); } return i.b(); }",
            "f",
            &[],
        ),
        (
            "a block-local receiver names accesses in its block",
            js,
            "class C { b() {} }\nclass D { b() {} }\nfunction f() { const i = new D(); { const i = new C(); i.b(); } }",
            "f",
            &["C.b"],
        ),
        (
            "a shadowing receiver's constructor returns a different instance",
            js,
            "class D { b() { return 1; } }\nclass C { constructor() { return new D(); } b() { return 2; } }\nfunction f() { const i = new D(); { const i = new C(); return i.b(); } }",
            "f",
            &[],
        ),
        (
            "a factory inherits a possible replacement from the base constructor",
            ts,
            "class D { b() {} }\nclass Base { constructor(x: boolean) { if (x) return new D(); } }\nclass C extends Base { static make() { return new this(true); } b() {} }\nfunction f() { const i = C.make(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "nested returns and bare returns do not replace the instance",
            js,
            "class C { constructor(x) { if (x) return; this.cb = () => { return {}; }; } b() {} }\nfunction f() { const i = new C(); return i.b(); }",
            "f",
            &["C.b"],
        ),
        (
            "a loop initializer has no established block scope",
            js,
            "class C { b() {} }\nfunction f() { for (const i = new C(); false;) { i.b(); } }",
            "f",
            &[],
        ),
        (
            "a destructuring declares it again",
            js,
            "class C { b() {} }\nfunction f(o, xs) { const i = new C(); return xs.map(({ i }) => i.b()); }",
            "f",
            &[],
        ),
        (
            "a parameter shadows the class",
            js,
            "class C { b() {} }\nfunction f(C) { const i = new C(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "an enclosing function's parameter shadows the class",
            js,
            "class C { b() {} }\nfunction f(C) { return () => { const i = new C(); return i.b(); }; }",
            "f",
            &[],
        ),
        (
            "an imported class",
            js,
            "import { C } from './c.js';\nfunction f() { const i = new C(); return i.b(); }",
            "f",
            &["C.b"],
        ),
        (
            "a shadowing receiver has an unchecked imported constructor",
            js,
            "import { C } from './c.js';\nfunction f(i) { { const i = new C(); return i.b(); } }",
            "f",
            &[],
        ),
        (
            "an aliased imported class uses its local name",
            js,
            "import { C as D } from './c.js';\nfunction f() { const i = new D(); return i.b(); }",
            "f",
            &["D.b"],
        ),
        (
            "a default-imported class",
            js,
            "import C from './c.js';\nfunction f() { const i = new C(); return i.b(); }",
            "f",
            &["C.b"],
        ),
        (
            "an imported factory cannot be checked in this file",
            js,
            "import { C } from './c.js';\nfunction f() { const i = C.make(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "a parameter shadows the imported class",
            js,
            "import { C } from './c.js';\nfunction f(C) { const i = new C(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "a top-level block shadows the imported class",
            js,
            "import { C } from './c.js';\nif (x) {\n  const C = Other;\n  function f() {\n    const i = new C();\n    return i.b();\n  }\n}",
            "if",
            &[],
        ),
        (
            "re-exporting the imported class keeps the plain mention",
            js,
            "import { C } from './c.js';\nexport { C };\nfunction f() { const i = new C(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "a type-only import is no value class",
            ts,
            "import type { C } from './c.js';\nfunction f() { const i = new C(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "an inline type-only import is no value class",
            ts,
            "import { type C } from './c.js';\nfunction f() { const i = new C(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "two receivers of two classes, one name",
            js,
            "class C { b() {} }\nclass D { b() {} }\nfunction f() { const i = new C(); const j = new D(); return i.b() + j.b(); }",
            "f",
            &["C.b", "D.b"],
        ),
        (
            "the file touches the class's prototype",
            js,
            "class C { b() {} }\nC.prototype.x = 1;\nfunction f() { const i = new C(); return i.b(); }",
            "f",
            &[],
        ),
        (
            "a module-level `const` is no function's",
            js,
            "class C { b() {} }\nconst i = new C();\nexport function f() { return i.b(); }",
            "f",
            &[],
        ),
        (
            "TypeScript, with a type annotation",
            ts,
            "class C { b(): number { return 1; } }\nfunction f(): number { const i: C = new C(); return i.b(); }",
            "f",
            &["C.b"],
        ),
        (
            "TypeScript, a nested class shadows it",
            ts,
            "class C { b(): number { return 1; } }\nfunction f(): number { class C { b(): number { return 2; } } const i = new C(); return i.b(); }",
            "f",
            &[],
        ),
    ];
    for (what, lang, src, symbol, want) in cases {
        let scan = scan_file(*lang, src).expect("parses");
        let sym = scan
            .symbols
            .iter()
            .find(|s| s.name == *symbol)
            .unwrap_or_else(|| panic!("{what}: no {symbol} in {:?}", scan.symbols));
        assert_eq!(sym.this_refs, *want, "{what}");
        assert!(sym.refs.iter().any(|r| r == "b"), "{what}: {:?}", sym.refs);
    }
}

#[test]
fn static_factories_may_return_other_factories() {
    let js = Language::JavaScript;
    let ts = Language::TypeScript;
    let cases: &[(&str, Language, &str, &[&str])] = &[
        (
            "luxon",
            js,
            r#"
            class DateTime {
                static invalid(r) { return new DateTime(r); }
                static fromObject(o) {
                    if (!o) return DateTime.invalid("bad");
                    return new DateTime(o);
                }
                toISO() {}
            }
            class Duration { toISO() {} }
            function f(o) { const d = DateTime.fromObject(o); return d.toISO(); }
        "#,
            &["DateTime.toISO"],
        ),
        (
            "typed factory",
            ts,
            r#"
            class DateTime {
                static invalid(r: string): DateTime { return new DateTime(); }
                static fromObject(o: object): DateTime {
                    if (!o) return DateTime.invalid("bad");
                    return new DateTime();
                }
                toISO() {}
            }
            function f(o: object) { const d = DateTime.fromObject(o); return d.toISO(); }
        "#,
            &["DateTime.toISO"],
        ),
        (
            "transitive",
            js,
            "class C {
            static a() { return C.b(); }
            static b() { return C.c(); }
            static c() { return new this(); }
            toISO() {}
        }
        function f() { const d = C.a(); return d.toISO(); }",
            &["C.toISO"],
        ),
        (
            "different class",
            js,
            "class D { static make() { return new D(); } }
        class C { static make() { return D.make(); } toISO() {} }
        function f() { const d = C.make(); return d.toISO(); }",
            &[],
        ),
    ];
    let check = |what: &str, lang, src: &str, want: &[&str]| {
        let scan = scan_file(lang, src).expect("parses");
        let sym = scan
            .symbols
            .iter()
            .find(|s| s.name == "f")
            .expect("function f");
        assert_eq!(sym.this_refs, want, "{what}");
        assert!(
            sym.refs.iter().any(|r| r == "toISO"),
            "{what}: {:?}",
            sym.refs
        );
    };
    for (what, lang, src, want) in cases {
        check(what, *lang, src, want);
    }
    for (what, methods) in [
        (
            "non-factory",
            "static a(x) { if (x) return C.b(); return new C(); } static b() { return {}; }",
        ),
        (
            "instance",
            "static a() { return C.b(); } b() { return new C(); }",
        ),
        (
            "mutual recursion",
            "static a(x) { return C.b(x); } static b(x) { return C.a(x); }",
        ),
        (
            "self recursion",
            "static a(x) { if (x) return new C(); return C.a(x); }",
        ),
        (
            "this call",
            "static a() { return this.b(); } static b() { return new C(); }",
        ),
        (
            "shadowed",
            "static a(C) { return C.b(); } static b() { return new C(); }",
        ),
        (
            "too deep",
            "static a(x) { if (x) return C.b(); return C.h(); }
            static b() { return C.c(); } static c() { return C.d(); }
            static d() { return C.e(); } static e() { return C.f(); }
            static f() { return C.g(); } static g() { return C.h(); }
            static h() { return C.i(); } static i() { return new C(); }",
        ),
    ] {
        let src = format!(
            "class C {{ {methods} toISO() {{}} }}
            function f() {{ const d = C.a(1); return d.toISO(); }}"
        );
        check(what, js, &src, &[]);
    }
}

/// The `ts-local-receivers` fixture (bead yonk-88k3): luxon's
/// `DateTime.fromObject` calls `inst.toISO()` on `const inst = new
/// DateTime(...)`, which is never `Duration.toISO`, though the test reaches
/// both classes. A receiver from a factory that may return something else
/// keeps reaching every reached class's `toISO`.
#[test]
fn local_receiver_calls_reach_only_their_class_lineage() {
    let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/ts-local-receivers");
    let map = TestMap::build(&dir, None).expect("fixture builds");
    let t = |names: &[&str]| -> Vec<String> {
        names.iter().map(|n| format!("tests/{n}.test.js")).collect()
    };
    let cases: &[(&str, &str, Vec<String>)] = &[
        // Not `object` or `factory`: they reach `Duration` but call
        // only `DateTime.toISO`.
        ("src/duration.js", "Duration.toISO", t(&["iso", "parsed"])),
        (
            "src/datetime.js",
            "DateTime.toISO",
            t(&["factory", "object", "parsed"]),
        ),
        (
            "src/duration.js",
            "Duration.toHuman",
            t(&["factory", "object", "parsed"]),
        ),
    ];
    for (path, entity, want) in cases {
        let sel = map.affected(&[ChangedEntity::entity(*path, *entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
        assert_eq!(&got, want, "{path}::{entity}");
    }
}

/// Imported local receivers resolve through their importing file, including
/// aliases and barrels (bead yonk-l55j). An imported factory, a parameter
/// shadowing the import, and a class that stays whole keep the plain mention.
#[test]
fn imported_receiver_calls_reach_only_their_class_lineage() {
    let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/ts-imported-receivers");
    let map = TestMap::build(&dir, None).expect("fixture builds");
    let t = |names: &[&str]| -> Vec<String> {
        names.iter().map(|n| format!("tests/{n}.test.js")).collect()
    };
    let cases: &[(&str, &str, Vec<String>)] = &[
        // `direct` and `aliased` construct DateTime, so they cannot call
        // Duration.toISO. The other functions keep their broad `toISO` mention.
        (
            "src/duration.js",
            "Duration.toISO",
            t(&["iso", "shadowed", "viaFactory", "wide"]),
        ),
        // `wide` never reaches DateTime. The factory and shadowed parameter
        // do, and their plain mentions therefore keep them selected too.
        (
            "src/datetime.js",
            "DateTime.toISO",
            t(&["aliased", "direct", "shadowed", "viaFactory"]),
        ),
    ];
    for (path, entity, want) in cases {
        let sel = map.affected(&[ChangedEntity::entity(*path, *entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
        assert_eq!(&got, want, "{path}::{entity}");
    }
}

/// `this.f.m()` in an instance method or constructor of a top-level class `C`
/// names a member of `D`'s lineage when field `f` is only ever assigned
/// instances of `D` during construction, and `C` has no bases, subclasses,
/// or other writes to `f` (bead yonk-gwjg).
#[test]
fn this_field_mentions_name_their_class() {
    let js = Language::JavaScript;
    let ts = Language::TypeScript;
    type FieldCase<'a> = (
        &'a str,
        Language,
        &'a str,
        &'a str,
        &'a [&'a str],
        &'a [&'a str],
    );
    // (what, language, source, symbol, its `this_refs`, its `field_refs`)
    let cases: &[FieldCase] = &[
        (
            "constructor assigns `new D()`, another method calls `this.s.toISO()`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "method of `C` shares the same name as `this.s.toISO()`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } toISO() { return this.s.toISO(); } }",
            "C.toISO",
            &["C.s", "C.toISO", "D.toISO"],
            &["toISO"],
        ),
        (
            "constructor assigns via a local static factory of `D`",
            js,
            "class D { static make() { return new D(); } toISO() {} }\nclass C { constructor() { this.s = D.make(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "constructor assigns `D` on multiple branches and ternary",
            js,
            "class D { static make() { return new D(); } toISO() {} }\nclass C { constructor(x, y) { if (x) { this.s = new D(); } else { this.s = y ? D.make() : new D(); } } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "arrow function inside instance method preserves `this`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } format(xs) { return xs.map(() => this.s.toISO()); } }",
            "C.format",
            &["C.format", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "optional chaining, parens, and TS non-null / type annotations",
            ts,
            "class D { toISO(): string { return ''; } }\nclass C { private s: D; constructor() { this.s = new D(); } format(): string { return (this.s!).toISO() + (this.s?.toISO() ?? ''); } }",
            "C.format",
            &["C.format", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "class field initializer without constructor",
            js,
            "class D { toISO() {} }\nclass C { s = new D(); format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "imported class `D` (named, aliased, default)",
            js,
            "import { DateTime as DT } from './dt.js';\nclass C { constructor() { this.s = new DT(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s", "DT.toISO"],
            &["toISO"],
        ),
        (
            "default-imported class `D`",
            js,
            "import DateTime from './dt.js';\nclass C { constructor() { this.s = new DateTime(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s", "DateTime.toISO"],
            &["toISO"],
        ),
        (
            "call directly inside `constructor` (`C` symbol)",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); this.s.toISO(); } }",
            "C",
            &["C.constructor", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "call inside getter (`C.get iso`)",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } get iso() { return this.s.toISO(); } }",
            "C.get iso",
            &["C.iso", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "static field `static s = ...` does not poison instance field `s`",
            js,
            "class D { toISO() {} }\nclass E { toISO() {} }\nclass C { static s = new E(); constructor() { this.s = new D(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "nested class inside method rebinds `this`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } format() { return class Nested { g() { return this.s.toISO(); } }; } }",
            "C.format",
            &["C.format"],
            &[],
        ),
        (
            "self-referential `new this()` in constructor",
            js,
            "class C { constructor(x) { if (x) this.s = new this(false); } format() { return this.s.toISO(); } toISO() {} }",
            "C.format",
            &["C.format", "C.s", "C.toISO"],
            &["toISO"],
        ),
        (
            "writing a property on `this.s` does not poison `s`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); this.s.tag = 'a'; } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "another independent class using field `s` does not poison `C.s`",
            js,
            "class D { toISO() {} }\nclass E { toISO() {} }\nclass Other { constructor() { this.s = new E(); } }\nclass C { constructor() { this.s = new D(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s", "D.toISO"],
            &["toISO"],
        ),
        (
            "luxon Interval shape: `this.s = config.start` stays broad",
            js,
            "class D { toISO() {} }\nclass C { constructor(cfg) { this.s = cfg.start; } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "constructor assigns two different classes to `this.s`",
            js,
            "class D { toISO() {} }\nclass E { toISO() {} }\nclass C { constructor(x) { this.s = x ? new D() : new E(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "another method reassigns `this.s`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } reset(x) { this.s = x; } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "arrow inside another method reassigns `this.s`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } later() { return () => { this.s = {}; }; } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "external write `c.s = ...` in the same file",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } format() { return this.s.toISO(); } }\nfunction patch(c, x) { c.s = x; }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "destructuring or augmented assignment to `this.s`",
            js,
            "class D { toISO() {} }\nclass C { constructor(o) { this.s = new D(); ({ s: this.s } = o); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "computed write `this[k] = ...` or `Object.assign(this, ...)`",
            js,
            "class D { toISO() {} }\nclass C { constructor(opts) { this.s = new D(); Object.assign(this, opts); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "dynamic `this[k] = ...` in a method",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } setField(k, v) { this[k] = v; } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "conflicting getter `get s()`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } get s() { return {}; } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "TypeScript parameter property",
            ts,
            "class D { toISO() {} }\nclass C { constructor(public s: D = new D()) {} format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "`C` has a base class",
            js,
            "class Base {}\nclass D { toISO() {} }\nclass C extends Base { constructor() { super(); this.s = new D(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "`C` has a same-file subclass",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } format() { return this.s.toISO(); } }\nclass Sub extends C {}",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "`C`'s prototype is touched",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } format() { return this.s.toISO(); } }\nC.prototype.x = 1;",
            "C.format",
            &[],
            &[],
        ),
        (
            "`D`'s prototype is touched",
            js,
            "class D { toISO() {} }\nD.prototype.x = 1;\nclass C { constructor() { this.s = new D(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "`static` method has class `this`, not instance `this`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } static format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "plain function inside method rebinds `this`",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } format(xs) { return xs.map(function () { return this.s.toISO(); }); } }",
            "C.format",
            &["C.format"],
            &[],
        ),
        (
            "name also mentioned another way in the same method",
            js,
            "class D { toISO() {} }\nclass C { constructor() { this.s = new D(); } format(o) { return this.s.toISO() + o.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "constructor parameter shadows `D`",
            js,
            "class D { toISO() {} }\nclass C { constructor(D) { this.s = new D(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "imported `D` re-exported stays broad",
            js,
            "import { D } from './d.js';\nexport { D };\nclass C { constructor() { this.s = new D(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
        (
            "imported factory cannot be checked",
            js,
            "import { D } from './d.js';\nclass C { constructor() { this.s = D.make(); } format() { return this.s.toISO(); } }",
            "C.format",
            &["C.format", "C.s"],
            &[],
        ),
    ];
    for (what, lang, src, symbol, want_this, want_field) in cases {
        let scan = scan_file(*lang, src).expect("parses");
        let sym = scan
            .symbols
            .iter()
            .find(|s| s.name == *symbol)
            .unwrap_or_else(|| panic!("{what}: no {symbol} in {:?}", scan.symbols));
        assert_eq!(sym.this_refs, *want_this, "{what}: this_refs");
        assert_eq!(sym.field_refs, *want_field, "{what}: field_refs");
        assert!(
            sym.refs.iter().any(|r| r == "toISO"),
            "{what}: {:?}",
            sym.refs
        );
    }
}

/// The `ts-this-fields` fixture (bead yonk-gwjg): `this.s.toISO()` on a field
/// assigned `new DateTime(...)` in the constructor reaches only `DateTime.toISO`
/// (even when the enclosing method is also named `toISO`, and through barrel
/// and alias imports), while `config.start`, a cross-file subclass overriding
/// `this.s`, and an unsplit target class keep their plain `toISO` mentions.
#[test]
fn this_field_calls_reach_only_their_class_lineage() {
    let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/ts-this-fields");
    let map = TestMap::build(&dir, None).expect("fixture builds");
    let t = |names: &[&str]| -> Vec<String> {
        names.iter().map(|n| format!("tests/{n}.test.js")).collect()
    };
    let cases: &[(&str, &str, Vec<String>)] = &[
        (
            "src/duration.js",
            "Duration.toISO",
            t(&["config", "iso", "subclass", "whole_target"]),
        ),
        (
            "src/datetime.js",
            "DateTime.toISO",
            t(&["aliased", "config", "interval", "same_name", "subclass"]),
        ),
        (
            "src/duration.js",
            "Duration.toHuman",
            t(&["aliased", "config", "interval", "same_name", "whole_target"]),
        ),
    ];
    for (path, entity, want) in cases {
        let sel = map.affected(&[ChangedEntity::entity(*path, *entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
        assert_eq!(&got, want, "{path}::{entity}");
    }
}

/// When one symbol calls the same method name on receivers of two classes,
/// narrowing applies only if every receiver's class resolves to a split class;
/// if any receiver class stayed whole, the symbol keeps its plain mention.
#[test]
fn multi_receiver_narrowing_falls_back_when_any_class_is_whole() {
    let dir = crate::test_support::TempDir::new("yonk-multi-receiver");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tests")).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name":"multi"}"#).unwrap();
    std::fs::write(
        root.join("src/classes.js"),
        r#"
export class DateTime { toISO() { return 'T'; } }
export class Other { toISO() { return 'O'; } }
export class Duration {
  static fromMillis() { return new Duration(); }
  toISO() { return 'PT'; }
  toHuman() { return '0ms'; }
}
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/whole.js"),
        r#"
export class WholeTarget extends ExternalBase { toISO() { return 'W'; } }
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/use.js"),
        r#"
import { DateTime, Other } from './classes.js';
import { WholeTarget } from './whole.js';
export function bothSplit() {
  const a = new DateTime();
  const b = new Other();
  return a.toISO() + b.toISO();
}
export function oneWhole() {
  const a = new DateTime();
  const b = new WholeTarget();
  return a.toISO() + b.toISO();
}
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("tests/split.test.js"),
        r#"
import { bothSplit } from '../src/use.js';
import { Duration } from '../src/classes.js';
test('split', () => {
  expect(Duration.fromMillis().toHuman()).toBe('0ms');
  expect(bothSplit()).toBe('TO');
});
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("tests/partial.test.js"),
        r#"
import { oneWhole } from '../src/use.js';
import { Duration } from '../src/classes.js';
test('partial', () => {
  expect(Duration.fromMillis().toHuman()).toBe('0ms');
  expect(oneWhole()).toBe('TW');
});
"#,
    )
    .unwrap();

    let map = TestMap::build(root, None).expect("builds");
    let chg = ChangedEntity::entity("src/classes.js", "Duration.toISO");
    let sel = map.affected(std::slice::from_ref(&chg));
    assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
    let got: Vec<String> = sel.tests.into_iter().map(|t| t.path).collect();
    assert_eq!(
        got,
        vec!["tests/partial.test.js"],
        "explain: {:?}",
        map.explain(&chg, "tests/split.test.js")
    );

    let sel_dt = map.affected(&[ChangedEntity::entity("src/classes.js", "DateTime.toISO")]);
    let got_dt: Vec<String> = sel_dt.tests.into_iter().map(|t| t.path).collect();
    assert_eq!(got_dt, vec!["tests/partial.test.js", "tests/split.test.js"]);
}

#[test]
fn typescript_class_shadowing_a_const_table_keeps_the_wildcard() {
    let src = "const UNITS = { h: 'hours' };
function norm(u) { class UNITS { static h = pick(); } return UNITS[u]; }
function f(o, u) { return o[norm(u)]; }";
    let scan = scan_file(Language::TypeScript, src).expect("parses");
    let f = scan.symbols.iter().find(|s| s.name == "f").expect("f");
    assert!(f.strs.contains(&ANY_MEMBER.to_string()), "{:?}", f.strs);
}

#[test]
fn local_dictionary_updates() {
    for body in [
        "const ret = {}; ret['x'+k] ||= []; return ret;",
        "let ret = {}; ret[k] += v;",
        "const ret = {}; ret[k] ??= 1;",
        "const ret = {}; for (const k of keys) { ret[k]++; } return ret;",
        "const ret = {}; --ret['x'+k];",
        "const ret = {}; ret.a = obj; ret['b'] = obj; ret['x'+k] ||= []; return ret;",
    ] {
        let src = format!("function f(k,v) {{ {body} }}");
        for lang in [Language::JavaScript, Language::TypeScript] {
            let scan = scan_file(lang, &src).expect("parses");
            let f = scan.symbols.iter().find(|s| s.name == "f").expect("f");
            assert!(!f.strs.iter().any(|s| s.starts_with(ANY_MEMBER)), "{src}");
            assert!(scan.forwarders.is_empty(), "{src}");
        }
    }
}

#[test]
fn typescript_literal_can_inherit_members() {
    let src = "function f(k: string, X: object) { return { __proto__: X }[k + 'x']; }";
    let scan = scan_file(Language::TypeScript, src).expect("parses");
    assert!(scan
        .symbols
        .iter()
        .any(|s| s.name == "f" && s.strs.iter().any(|key| key.starts_with(ANY_MEMBER))));
}

#[test]
fn uncertain_dictionary_updates_still_read_members() {
    for body in [
        "const ret = { __proto__: obj };",
        "const ret = {}; Object.setPrototypeOf(ret, obj);",
        "const ret = {}; Reflect.setPrototypeOf(ret, obj);",
        "var ret = {};",
        "const ret = obj;",
        "let ret = {}; ret = obj;",
        "const ret = {}; const alias = ret;",
        "const ret = {}; use(ret);",
        "const ret = {}; ret.m();",
        "const ret = {}; ret[k]();",
        "const ret = {}; ret.__proto__ = obj;",
        "const ret = {}; ret['__proto__'] = obj;",
        "const ret = {}; try {} catch(ret) {}",
        "const ret = {}; if(k) { return ret; }",
        "const ret = {}; ({ret} = obj);",
        "const ret = {}; for(ret of xs) {}",
        "const ret = {}; const p = '__proto__'; ret[p] = obj;",
        "const ret = {}; ret['__pro' + 'to__'] = obj;",
        "const ret = {}; ret[k] &&= obj;",
        r"const ret = {}; ret['\u005f_proto__'] = obj;",
        "const ret = {}; ret[`__proto__`] = obj;",
        "const ret = {}; [ret[k]] = [obj];",
        "const ret = {}; for (ret[k] of [obj]) {}",
        "const ret = {}; for (const s in src) ret[s] = src[s];",
    ] {
        let src = format!("function f(k,obj) {{ {body} ret['x'+k] += 1; }}");
        let scan = scan_file(Language::JavaScript, &src).expect("parses");
        let f = scan.symbols.iter().find(|s| s.name == "f").expect("f");
        assert!(f.strs.iter().any(|s| s.starts_with(ANY_MEMBER)), "{src}");
    }
}

#[test]
fn typescript_classes_shadow_local_dictionaries() {
    for src in [
        "function f(k, obj) { const ret = {}; { class ret extends Base {} ret['x'+k] += 1; } }",
        "function f(k, obj) { const ret = {}; { abstract class ret extends Base {} ret['x'+k] ||= []; } }",
    ] {
        let scan = scan_file(Language::TypeScript, src).expect("parses");
        let f = scan.symbols.iter().find(|s| s.name == "f").expect("f");
        assert!(f.strs.iter().any(|s| s.starts_with(ANY_MEMBER)), "{src}");
    }
}

#[test]
fn forward_receiver_selection() {
    let dir = crate::test_support::manifest_dir().join("src/verify/fixtures/ts-forward-receivers");
    let tmp = crate::test_support::TempDir::new("yonk-forward-receivers");
    let root = tmp.path();
    for folder in ["src", "tests"] {
        std::fs::create_dir(root.join(folder)).expect("fixture directory");
    }
    // Widening applies to Clock.get itself, so every test reaching it is
    // affected. Store can cause widening without depending on Clock.
    let cases: &[(&[&str], &[&str])] = &[
        (
            &[
                "package.json",
                "src/clock.js",
                "src/cache.js",
                "tests/hours.test.js",
                "tests/days.test.js",
                "tests/built.test.js",
            ],
            &["hours"],
        ),
        (&["src/store.js", "tests/store.test.js"], &["days", "hours"]),
        (
            &["src/shadow.js", "tests/shadow.test.js"],
            &["days", "hours", "shadow"],
        ),
    ];
    for &(files, want) in cases {
        for file in files {
            std::fs::copy(dir.join(file), root.join(file)).expect("copy fixture");
        }
        let map = TestMap::build(root, None).expect("fixture builds");
        let sel = map.affected(&[ChangedEntity::entity("src/clock.js", "Clock.hours")]);
        assert!(sel.unmapped.is_empty());
        let got: Vec<_> = sel.tests.into_iter().map(|t| t.path).collect();
        let expected: Vec<_> = want.iter().map(|n| format!("tests/{n}.test.js")).collect();
        assert_eq!(got, expected, "added {files:?}");
    }
}

#[test]
fn forward_receiver_requires_unambiguous_collection() {
    let map = "let c = new Map();";
    for (setup, call, keep) in [
        (map, "c.get(k)", false),
        ("const c = new Map();", "c?.get(k)", false),
        (
            "let c = new WeakMap(); c.set(a,b); c.clear();",
            "c.get(k)",
            false,
        ),
        ("export const c = new Set();", "c.get(k)", false),
        ("var c = new WeakSet();", "c.get(k)", false),
        ("const c = new URLSearchParams();", "c.get(k)", false),
        ("const c = new Headers();", "c.get(k)", false),
        ("const c = new FormData();", "c.get(k)", false),
        ("let c = new Map(); c = new Map();", "c.get(k)", true),
        ("let c = new Map(); c.get = g;", "c.get(k)", true),
        ("let c = new Map(); c.get += g;", "c.get(k)", true),
        ("let c = new Map(); function h(c,k){c.get(k)}", "k", true),
        (
            "import Map from './m'; let c = new Map();",
            "c.get(k)",
            true,
        ),
        ("class Map{} const c = new Map();", "c.get(k)", true),
        (
            "Map.prototype.get = g; let c = new Map();",
            "c.get(k)",
            true,
        ),
        ("const c = new Store();", "c.get(k)", true),
        (map, "this.c.get(k)", true),
        (map, "end.diff().get(k)", true),
        (map, "(c).get(k)", true),
        (map, "(c as any).get(k)", true),
        (map, "c.get.call(o,k)", true),
        (map, "c.get.apply(o,[k])", true),
        (map, "c.get.bind(o,k)", true),
        ("let c = new Map(); f(c);", "c.get(k)", true),
        ("let c = new Map(); {const {c} = o;}", "c.get(k)", true),
        ("let c = new Map(); f({c});", "c.get(k)", true),
        ("let c = new Map(); c[k];", "c.get(k)", true),
        ("let c = new Map(); export {c};", "c.get(k)", true),
        ("let c = new Map(); {let c = new Map();}", "c.get(k)", true),
        ("", "(()=>{let c = new Map(); return c.get(k)})()", true),
    ] {
        let src = format!("{setup} export function relay(k) {{return {call};}}");
        let scan = scan_file(Language::TypeScript, &src).expect("parses");
        assert_eq!(
            scan.imported_calls.iter().any(|c| c.name == "get"),
            keep,
            "{src}"
        );
    }
}

/// A receiver returned by a same-file helper names the class that every
/// return of the helper makes (bead yonk-dywjv); any doubt keeps the plain
/// mention.
#[test]
fn helper_receiver_mentions_name_their_class() {
    let js = Language::JavaScript;
    let ts = Language::TypeScript;
    let classes = r#"
class DateTime {
  static fromMillis(n) { return new DateTime(n); }
  static maybe(x) { if (x) return null; return new DateTime(x); }
  toISO() { return 'T'; }
}
class Duration { toISO() { return 'PT'; } }
"#;
    let import = "import { DateTime } from './datetime.js';\n";
    let through_const = "function f() { const dt = dtMaker(); return dt.toISO(); }";
    let direct = "function f() { return dtMaker().toISO(); }";
    let arrow = "const dtMaker = () => DateTime.fromMillis(0);";
    let known: &[&str] = &["DateTime.toISO"];
    // (what, language, classes or import, helper, `f`, its `this_refs`)
    type Case<'a> = (&'a str, Language, &'a str, &'a str, &'a str, &'a [&'a str]);
    let cases: &[Case] = &[
        ("an arrow helper", js, classes, arrow, through_const, known),
        ("called directly", js, classes, arrow, direct, known),
        (
            "called in a nested function",
            js,
            classes,
            arrow,
            "function f(xs) { return xs.map(() => (dtMaker()).toISO()); }",
            known,
        ),
        (
            "a function with two returns of one class",
            js,
            classes,
            "function dtMaker(x) { if (x) { return new DateTime(x); } return /* now */ DateTime.fromMillis(0); }",
            through_const,
            known,
        ),
        (
            "a function expression",
            js,
            classes,
            "const dtMaker = function () { return new DateTime(); };",
            through_const,
            known,
        ),
        (
            "a nested function's return is not the helper's",
            js,
            classes,
            "function dtMaker(xs) { xs.map((x) => { return x; }); return new DateTime(); }",
            through_const,
            known,
        ),
        (
            "an exported const",
            js,
            classes,
            "export const dtMaker = () => DateTime.fromMillis(0);",
            through_const,
            known,
        ),
        (
            "a typed TypeScript helper",
            ts,
            classes,
            "const dtMaker = (): DateTime => (new DateTime(0) as DateTime);",
            "function f(): string { const dt: DateTime = dtMaker(); return dt.toISO(); }",
            known,
        ),
        (
            "a new instance of an imported class",
            js,
            import,
            "const dtMaker = () => new DateTime(0);",
            through_const,
            known,
        ),
        (
            "two return classes",
            js,
            classes,
            "function dtMaker(x) { if (x) return new Duration(); return new DateTime(); }",
            through_const,
            &[],
        ),
        (
            "an unknown return",
            js,
            classes,
            "function dtMaker(x) { if (x) return other(x); return new DateTime(); }",
            through_const,
            &[],
        ),
        (
            "a bare return",
            js,
            classes,
            "function dtMaker(x) { if (x) return; return new DateTime(); }",
            through_const,
            &[],
        ),
        (
            "no return",
            js,
            classes,
            "function dtMaker() { new DateTime(); }",
            through_const,
            &[],
        ),
        (
            "a reassigned function",
            js,
            classes,
            "function dtMaker() { return new DateTime(); }\ndtMaker = () => new Duration();",
            through_const,
            &[],
        ),
        (
            "a `let` helper",
            js,
            classes,
            "let dtMaker = () => new DateTime();",
            through_const,
            &[],
        ),
        (
            "a helper returning its parameter",
            js,
            classes,
            "const dtMaker = (dt) => dt;",
            "function f(x) { const dt = dtMaker(x); return dt.toISO(); }",
            &[],
        ),
        (
            "a parameter named as the class",
            js,
            classes,
            "const dtMaker = (DateTime) => new DateTime();",
            through_const,
            &[],
        ),
        (
            "a helper passed as a value",
            js,
            classes,
            "const dtMaker = () => new DateTime();\nregister(dtMaker);",
            through_const,
            &[],
        ),
        (
            "a helper in an export list",
            js,
            classes,
            "const dtMaker = () => new DateTime();\nexport { dtMaker };",
            through_const,
            &[],
        ),
        (
            "a parameter shadows the helper",
            js,
            classes,
            arrow,
            "function f(dtMaker) { return dtMaker().toISO(); }",
            &[],
        ),
        (
            "an escaped parameter shadows the helper",
            js,
            classes,
            arrow,
            "function f(dt\\u004daker) { return dtMaker().toISO(); }",
            &[],
        ),
        (
            "an async helper returns a promise",
            js,
            classes,
            "const dtMaker = async () => new DateTime();",
            direct,
            &[],
        ),
        (
            "a generator returns an iterator",
            js,
            classes,
            "function* dtMaker() { return new DateTime(); }",
            direct,
            &[],
        ),
        (
            "a generator expression",
            js,
            classes,
            "const dtMaker = function* () { return new DateTime(); };",
            direct,
            &[],
        ),
        (
            "a replaced factory",
            js,
            classes,
            "const dtMaker = () => DateTime.fromMillis(0);\nDateTime.fromMillis = other;",
            through_const,
            &[],
        ),
        (
            "a factory with an unknown return",
            js,
            classes,
            "const dtMaker = () => DateTime.maybe(0);",
            through_const,
            &[],
        ),
        (
            "a constructor returning another object",
            js,
            "class Duration { toISO() {} }\nclass DateTime { constructor() { return new Duration(); } toISO() {} }\n",
            "const dtMaker = () => new DateTime();",
            direct,
            &[],
        ),
        (
            "an imported factory cannot be checked in this file",
            js,
            import,
            arrow,
            through_const,
            &[],
        ),
    ];
    for (what, lang, head, helper, f, want) in cases {
        let src = format!("{head}{helper}\n{f}\n");
        let scan = scan_file(*lang, &src).expect("parses");
        let sym = scan
            .symbols
            .iter()
            .find(|s| s.name == "f")
            .unwrap_or_else(|| panic!("{what}: no f in {:?}", scan.symbols));
        assert_eq!(sym.this_refs, *want, "{what}");
        assert!(
            sym.refs.iter().any(|r| r == "toISO"),
            "{what}: {:?}",
            sym.refs
        );
    }
}

/// A repo with `DateTime` and `Duration`, both with a `toISO`, plus `files`;
/// returns the tests selected for a changed `Duration.toISO` and
/// `DateTime.toISO`.
fn iso_selection(files: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
    let dir = crate::test_support::TempDir::new("yonk-helper-receiver");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tests")).unwrap();
    let shared = [
        ("package.json", r#"{"name":"helpers"}"#),
        (
            "src/datetime.js",
            r#"
export class DateTime {
  static fromMillis(n) { return new DateTime(n); }
  toISO() { return 'T'; }
}
const dtMaker = () => DateTime.fromMillis(0);
export function utcIso() { const dt = dtMaker(); return dt.toISO(); }
"#,
        ),
        (
            "src/duration.js",
            r#"
export class Duration {
  static fromMillis(n) { return new Duration(n); }
  toISO() { return 'PT'; }
  toHuman() { return '0ms'; }
}
"#,
        ),
    ];
    for (path, text) in shared.iter().chain(files) {
        std::fs::write(root.join(path), text).unwrap();
    }
    let map = TestMap::build(root, None).expect("builds");
    let selected = |path: &str, entity: &str| -> Vec<String> {
        let sel = map.affected(&[ChangedEntity::entity(path, entity)]);
        assert!(sel.unmapped.is_empty(), "unmapped: {:?}", sel.unmapped);
        sel.tests.into_iter().map(|t| t.path).collect()
    };
    (
        selected("src/duration.js", "Duration.toISO"),
        selected("src/datetime.js", "DateTime.toISO"),
    )
}

/// A test whose receiver comes from a helper returning only a DateTime has
/// no link to `Duration.toISO`, though it reaches `Duration` (bead
/// yonk-dywjv). A helper returning an imported factory's result keeps it.
#[test]
fn helper_receiver_calls_reach_only_their_class_lineage() {
    let (duration, datetime) = iso_selection(&[
        (
            "tests/helper.test.js",
            r#"
import { utcIso } from '../src/datetime.js';
import { Duration } from '../src/duration.js';
test('helper', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(utcIso()).toBe('T');
});
"#,
        ),
        (
            "tests/ctor.test.js",
            r#"
import { DateTime } from '../src/datetime.js';
import { Duration } from '../src/duration.js';
const dtMaker = () => new DateTime(0);
test('ctor', () => {
  const dt = dtMaker();
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(dt.toISO()).toBe('T');
});
"#,
        ),
        (
            "tests/imported.test.js",
            r#"
import { DateTime } from '../src/datetime.js';
import { Duration } from '../src/duration.js';
const dtMaker = () => DateTime.fromMillis(0);
test('imported', () => {
  const dt = dtMaker();
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(dt.toISO()).toBe('T');
});
"#,
        ),
        (
            "tests/iso.test.js",
            r#"
import { Duration } from '../src/duration.js';
test('iso', () => {
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(Duration.fromMillis(0).toISO()).toBe('PT');
});
"#,
        ),
    ]);
    assert_eq!(duration, ["tests/imported.test.js", "tests/iso.test.js"]);
    assert_eq!(
        datetime,
        [
            "tests/ctor.test.js",
            "tests/helper.test.js",
            "tests/imported.test.js"
        ]
    );
}

/// Helpers that may return something other than a DateTime keep their test
/// linked to `Duration.toISO`.
#[test]
fn uncertain_helper_receivers_keep_the_link() {
    let cases = [
        (
            "two return classes",
            "function dtMaker(x) { if (x) return new Duration(0); return new DateTime(0); }",
        ),
        (
            "an unknown return",
            "function dtMaker(x) { if (x) return globalThis.made; return new DateTime(0); }",
        ),
        (
            "a reassigned helper",
            "function dtMaker() { return new DateTime(0); }\ndtMaker = () => new Duration(0);",
        ),
        (
            "the object as a parameter",
            "const made = new Duration(0);\nconst dtMaker = (dt) => dt;",
        ),
    ];
    for (what, helper) in cases {
        let test = format!(
            r#"
import {{ DateTime }} from '../src/datetime.js';
import {{ Duration }} from '../src/duration.js';
{helper}
test('kept', () => {{
  const dt = dtMaker(globalThis.made);
  expect(Duration.fromMillis(0).toHuman()).toBe('0ms');
  expect(dt.toISO()).toBe('PT');
}});
"#
        );
        let (duration, _) = iso_selection(&[("tests/kept.test.js", &test)]);
        assert_eq!(duration, ["tests/kept.test.js"], "{what}");
    }
}
