//! A checked exception one side adds to a Java method or constructor, and a
//! lambda or method reference the other side adds that uses it for a JDK
//! functional interface, whose method declares none (bead yonk-1lp83.307).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// exception and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    throws: String,
    uses: String,
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The bead's `K.java` and `U.java`.
const K: &str = "class K { static void m() { } }\n";
const K_THROWS: &str =
    "class K { static void m() throws java.io.IOException { throw new java.io.IOException(); } }\n";
const U: &str = "class U {\n}\n";

const LAMBDA: &str = "a lambda for `Runnable` that calls it and does not catch it";
const REFERENCE: &str = "a method reference to it for `Runnable`, which may not throw it";

fn file(path: &'static str, base: &str, throws: &str, uses: &str) -> File {
    File {
        path,
        base: base.into(),
        throws: throws.into(),
        uses: uses.into(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `K` with this member, which gets the exception: `{` ends its header.
fn k(member: &str) -> File {
    let old = format!("class K {{\n    {member}\n}}\n");
    let (head, body) = member.split_once('{').unwrap();
    let new = format!("class K {{\n    {head}throws java.io.IOException {{{body}\n}}\n");
    file("K.java", &old, &new, &old)
}

/// The bead's `K.java`, and `U.java` with these lines in its class.
fn members(text: &str) -> Vec<File> {
    unit(&format!("class U {{\n{text}\n}}\n"))
}

/// The bead's `K.java`, and this `U.java`, which replaces an empty class.
fn unit(text: &str) -> Vec<File> {
    vec![file("K.java", K, K_THROWS, K), file("U.java", U, U, text)]
}

/// The bead's `K.java`, and `U.java` with this statement in a method.
fn body(text: &str) -> Vec<File> {
    members(&format!("void f() {{\n{text}\n}}"))
}

/// `K` with this member, and `U.java` with these lines in its class.
fn with(member: &str, text: &str) -> Vec<File> {
    let mut files = members(text);
    files[0] = k(member);
    files
}

fn plus(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
}

fn java() -> Language {
    Language::from_path(Path::new("X.java")).unwrap()
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.throws, &f.uses);
    assert_eq!(text, merge(&f.uses, &f.throws), "{name}");
    text
}

/// Every finding, of any kind, when `thrower` adds the exception.
fn findings(name: &str, files: &[File], thrower: MergeSide) -> Vec<Finding> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.throws, &f.uses, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match thrower {
                MergeSide::Ours => (&f.throws, &f.uses),
                MergeSide::Theirs => (&f.uses, &f.throws),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

/// The finding in `U.java` for what the other side `added`.
fn finding(thrower: MergeSide, symbol: &str, added: &str) -> Finding {
    let (t, u) = match thrower {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    let what = match symbol {
        "K" => "the constructor of `K`".to_string(),
        _ => format!("`K.{symbol}`"),
    };
    Finding {
        path: Some("U.java".into()),
        kind: FindingKind::BrokenReference,
        symbol: symbol.into(),
        side: Some(thrower),
        message: format!("{t} made {what} throw `IOException`, but {u} added {added}"),
    }
}

/// Each case gives exactly these findings in both side orders: the symbol, and
/// what was added.
fn found(cases: Vec<(&str, Vec<File>, &str, Vec<String>)>) {
    for (name, files, symbol, added) in cases {
        for side in SIDES {
            let want: Vec<Finding> = added.iter().map(|a| finding(side, symbol, a)).collect();
            assert_eq!(findings(name, &files, side), want, "{name} ({side:?})");
        }
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            assert_eq!(findings(name, &files, side), [], "{name} ({side:?})");
        }
    }
}

fn lambda(line: usize) -> Vec<String> {
    vec![format!("{LAMBDA} (line {line})")]
}

fn reference(line: usize) -> Vec<String> {
    vec![format!("{REFERENCE} (line {line})")]
}

#[test]
fn the_beads_cases_are_reported_once() {
    let of = |text: &str| members(&format!("    Runnable r() {{ return {text}; }}"));
    for (files, side, message) in [
        (of("() -> K.m()"), MergeSide::Ours, "ours made `K.m` throw `IOException`, but theirs added a lambda for `Runnable` that calls it and does not catch it (line 2)"),
        (of("() -> K.m()"), MergeSide::Theirs, "theirs made `K.m` throw `IOException`, but ours added a lambda for `Runnable` that calls it and does not catch it (line 2)"),
        (of("K::m"), MergeSide::Ours, "ours made `K.m` throw `IOException`, but theirs added a method reference to it for `Runnable`, which may not throw it (line 2)"),
        (of("K::m"), MergeSide::Theirs, "theirs made `K.m` throw `IOException`, but ours added a method reference to it for `Runnable`, which may not throw it (line 2)"),
    ] {
        let want = Finding {
            path: Some("U.java".into()),
            kind: FindingKind::BrokenReference,
            symbol: "m".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(message, &files, side), [want]);
    }
}

#[test]
fn a_lambda_for_a_jdk_interface_is_reported() {
    let import = |name: &str, member: &str, text: &str| {
        let mut files = unit(&format!(
            "import java.util.function.{name};\nclass U {{\n{text}\n}}\n"
        ));
        files[0] = k(member);
        files
    };
    let other = |name: &str| {
        vec![format!(
            "a lambda for `{name}` that calls it and does not catch it (line 3)"
        )]
    };
    let io = "static void io() throws java.io.IOException { }\n";
    found(vec![
        ("a local", body("Runnable r = () -> K.m();"), "m", lambda(3)),
        ("a final local", body("final Runnable r = () -> K.m();"), "m", lambda(3)),
        ("a full name", body("java.lang.Runnable r = () -> K.m();"), "m", lambda(3)),
        ("a block", body("Runnable r = () -> {\nint x = 1;\nK.m();\n};"), "m", lambda(5)),
        ("a return in an if", members("Runnable r(boolean b) {\nif (b) { return () -> K.m(); }\nreturn null;\n}"), "m", lambda(3)),
        ("a constructor's local", members("U() {\nRunnable r = () -> K.m();\n}"), "m", lambda(3)),
        ("two, by the first line", body("Runnable r = () -> K.m();\nRunnable s = () -> K.m();"), "m", lambda(3)),
        (
            "a Supplier",
            import("Supplier", "static int m() { return 1; }", "Supplier<Integer> s() { return () -> K.m(); }"),
            "m",
            other("Supplier"),
        ),
        (
            "a glob import",
            import("*", "static int m() { return 1; }", "IntSupplier s() { return () -> K.m(); }"),
            "m",
            other("IntSupplier"),
        ),
        (
            "a Function",
            import("Function", "static int m(int x) { return x; }", "Function<Integer, Integer> s() { return x -> K.m(x); }"),
            "m",
            other("Function"),
        ),
        (
            "a Consumer",
            import("Consumer", "static void m(String x) { }", "Consumer<String> s() { return (x) -> { K.m(x); }; }"),
            "m",
            other("Consumer"),
        ),
        ("k.m()", with("void m() { }", "Runnable r(K k) { return () -> k.m(); }"), "m", lambda(2)),
        ("this.k.m()", with("void m() { }", "K k;\nRunnable r() { return () -> this.k.m(); }"), "m", lambda(3)),
        ("new K()", with("K() { }", "Runnable r() { return () -> new K(); }"), "K", lambda(2)),
        (
            "a try around the lambda",
            members(&format!("{io}void f() {{\ntry {{\nio();\nRunnable r = () -> K.m();\n}} catch (java.io.IOException e) {{ }}\n}}")),
            "m",
            lambda(6),
        ),
        (
            "the method declares it",
            members("Runnable r() throws java.io.IOException { return () -> K.m(); }"),
            "m",
            lambda(2),
        ),
        (
            "a finally around the lambda",
            members("Runnable r() {\ntry {\nreturn () -> K.m();\n} finally { for (;;) { break; } }\n}"),
            "m",
            lambda(4),
        ),
        (
            "another exception caught",
            body("Runnable r = () -> {\ntry { K.m(); } catch (IllegalStateException e) { }\n};"),
            "m",
            lambda(4),
        ),
        (
            "a sure lambda inside an argument",
            members("static void use(java.util.concurrent.Callable<Object> c) { }\nvoid f() {\nuse(() -> {\nRunnable r = () -> K.m();\nreturn r;\n});\n}"),
            "m",
            lambda(5),
        ),
    ]);
}

#[test]
fn a_method_reference_for_a_jdk_interface_is_reported() {
    let import = |name: &str, member: &str, text: &str| {
        let mut files = unit(&format!(
            "import java.util.function.{name};\nclass U {{\n{text}\n}}\n"
        ));
        files[0] = k(member);
        files
    };
    let other = |name: &str| {
        vec![format!(
            "a method reference to it for `{name}`, which may not throw it (line 3)"
        )]
    };
    found(vec![
        ("a local", body("Runnable r = K::m;"), "m", reference(3)),
        (
            "a Supplier",
            import("Supplier", "static int m() { return 1; }", "Supplier<Integer> s() { return K::m; }"),
            "m",
            other("Supplier"),
        ),
        (
            "a Function",
            import("Function", "static int m(int x) { return x; }", "Function<Integer, Integer> s() { return K::m; }"),
            "m",
            other("Function"),
        ),
        (
            "a BiConsumer",
            import("BiConsumer", "static void m(int x, int y) { }", "BiConsumer<Integer, Integer> s() { return K::m; }"),
            "m",
            other("BiConsumer"),
        ),
        ("k::m", with("void m() { }", "Runnable r(K k) { return k::m; }"), "m", reference(2)),
        ("this.k::m", with("void m() { }", "K k;\nRunnable r() { return this.k::m; }"), "m", reference(3)),
        ("a field k::m", with("void m() { }", "K k;\nRunnable r() { return k::m; }"), "m", reference(3)),
        ("new K()::m", with("void m() { }", "Runnable r() { return new K()::m; }"), "m", reference(2)),
        (
            "a try around it and a throws",
            members("static void io() throws java.io.IOException { }\nvoid f() throws java.io.IOException {\ntry {\nio();\nRunnable r = K::m;\n} catch (java.io.IOException e) { }\n}"),
            "m",
            reference(6),
        ),
    ]);
}

/// Each use has its own finding, and a call keeps its message.
#[test]
fn each_use_is_reported_on_its_own() {
    let files = members("Runnable a() { return K::m; }\nRunnable b() { return () -> K.m(); }\nvoid c() { K.m(); }");
    let call = "a call that neither catches nor declares it".to_string();
    let added = [vec![call], lambda(3), reference(2)].concat();
    found(vec![("all three", files, "m", added)]);

    let mut two = members("Runnable b() { return () -> K.m(); }");
    two[0].throws = K_THROWS.replace("throws ", "throws InterruptedException, ");
    let found = findings("two exceptions", &two, MergeSide::Ours);
    let messages: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(messages, ["ours made `K.m` throw `IOException`, `InterruptedException`, but theirs added a lambda for `Runnable` that calls it and does not catch any of them (line 2)"]);
}

#[test]
fn an_interface_that_may_declare_it_is_not_reported() {
    let own = "interface Runnable { void run() throws java.io.IOException; }\n";
    let task = "interface Task { void run() throws java.io.IOException; }\n";
    let returns = "Runnable r() { return () -> K.m(); }\nRunnable s() { return K::m; }";
    let int = "static int m() { return 1; }";
    let imported = |import: &str, name: &str| {
        let mut files = unit(&format!(
            "import {import};\nclass U {{\n{name}<Integer> r() {{ return () -> K.m(); }}\n{name}<Integer> s() {{ return K::m; }}\n}}\n"
        ));
        files[0] = k(int);
        files
    };
    no_finding(vec![
        (
            "a Callable",
            imported("java.util.concurrent.Callable", "Callable"),
        ),
        (
            "a library's Supplier",
            imported("q.Supplier", "Supplier"),
        ),
        (
            "a Supplier not imported",
            imported("java.util.List", "Supplier"),
        ),
        (
            "a project interface",
            plus(
                members("Task r() { return () -> K.m(); }\nTask s() { return K::m; }"),
                same("Task.java", task),
            ),
        ),
        (
            "a project Runnable",
            plus(members(returns), same("Runnable.java", own)),
        ),
        (
            "a nested Runnable",
            members(&format!("{own}{returns}")),
        ),
        (
            "a type parameter",
            unit(&format!("class U<Runnable> {{\n{returns}\n}}\n")),
        ),
        (
            "a supertype not seen may have a Runnable",
            unit(&format!("class U extends q.Base {{\n{returns}\n}}\n")),
        ),
        (
            "an array",
            members("Runnable[] r() { return null; }\nRunnable s()[] { return null; }\nvoid f() { Runnable[] a = { () -> K.m(), K::m }; Runnable b[] = { K::m }; }"),
        ),
    ]);
}

#[test]
fn a_lambda_that_handles_it_is_not_reported() {
    let caught = |text: &str| body(&format!("Runnable r = () -> {{\n{text}\n}};"));
    no_finding(vec![
        (
            "the exception",
            caught("try { K.m(); } catch (java.io.IOException e) { }"),
        ),
        ("a parent", caught("try { K.m(); } catch (Exception e) { }")),
        (
            "one of two",
            caught("try { K.m(); } catch (IllegalStateException | java.io.IOException e) { }"),
        ),
        (
            "an exception not seen",
            caught("try { K.m(); } catch (q.Unknown e) { }"),
        ),
        (
            "a return in a finally",
            caught("try { K.m(); } finally { return; }"),
        ),
    ]);
}

#[test]
fn a_place_without_a_certain_type_is_not_reported() {
    let used = |text: &str| {
        members(&format!(
            "static void use(Runnable r) {{ }}\nvoid f(boolean b) {{\n{text}\n}}"
        ))
    };
    no_finding(vec![
        ("an argument lambda", used("use(() -> K.m());")),
        ("an argument reference", used("use(K::m);")),
        (
            "an argument in a sure lambda",
            used("Runnable r = () -> use(() -> K.m());"),
        ),
        (
            "a reference as an argument in a sure lambda",
            used("Runnable r = () -> use(K::m);"),
        ),
        (
            "a lambda a lambda returns",
            used("java.util.concurrent.Callable<Task> r = () -> { return () -> K.m(); };"),
        ),
        ("a cast", used("Object r = (Runnable) () -> K.m();\nObject s = (Runnable) K::m;")),
        (
            "a ternary",
            used("Runnable r = b ? () -> K.m() : null;\nRunnable s = b ? K::m : null;"),
        ),
        ("parentheses", used("Runnable r = (() -> K.m());")),
        (
            "an assignment",
            used("Runnable r;\nr = () -> K.m();\nr = K::m;"),
        ),
        (
            "fields",
            members("Runnable r = () -> K.m();\nstatic Runnable s = K::m;"),
        ),
        (
            "an initializer",
            members("{\nRunnable r = () -> K.m();\n}\nstatic {\nRunnable r = K::m;\n}"),
        ),
        (
            "an anonymous class in the lambda",
            used("Runnable r = () -> {\nnew Object() { void g() throws java.io.IOException { K.m(); } };\n};"),
        ),
        (
            "an unknown annotation",
            members("@lombok.SneakyThrows Runnable r() { return () -> K.m(); }\n@lombok.SneakyThrows Runnable s() { return K::m; }"),
        ),
    ]);
}

#[test]
fn an_unclear_method_or_a_use_that_never_compiled_is_not_reported() {
    let uses = "Runnable r() { return () -> K.m(); }\nRunnable s() { return K::m; }";
    let mut unchecked = members(uses);
    unchecked[0].throws = K.replace("m() {", "m() throws IllegalStateException {");
    let mut overloaded = members(uses);
    let more = |text: &str| text.replace("class K {", "class K { static void m(int... x) { }");
    overloaded[0] = file("K.java", &more(K), &more(K_THROWS), &more(K));
    no_finding(vec![
        ("an unchecked exception", unchecked),
        ("an overload", overloaded),
        (
            "an instance method through its type",
            with("void m() { }", uses),
        ),
        (
            "a static method through a variable",
            with("static void m() { }", "Runnable r(K k) { return k::m; }"),
        ),
        (
            "another number of parameters",
            with("static void m(int x) { }", "Runnable s() { return K::m; }"),
        ),
        (
            "K::new",
            with("K() { }", "Runnable s() { return K::new; }"),
        ),
        (
            "a variable K of another type",
            members("Runnable r(q.X K) { return () -> K.m(); }\nRunnable s(q.X K) { return K::m; }"),
        ),
        (
            "a lambda parameter K",
            members("void f() { java.util.function.IntConsumer c = K -> K.m(); }"),
        ),
    ]);
}

#[test]
fn a_use_the_merge_did_not_break_is_not_reported() {
    let one = "class U {\n    Runnable a() { return () -> K.m(); }\n\n    int x;\n\n    int y;\n}\n";
    let two = one.replace("int y;", "int y;\n    Runnable b() { return () -> K.m(); }");
    let to_reference = |text: &str| text.replace("() -> K.m()", "K::m");
    let empty = one.replace("    Runnable a() { return () -> K.m(); }\n", "");
    let own = |base: &str, throws: &str, uses: &str| {
        vec![
            file("K.java", K, K_THROWS, K),
            file("U.java", base, throws, uses),
        ]
    };
    let already = |uses: &str| {
        vec![
            same("K.java", K_THROWS),
            file("U.java", U, U, uses),
        ]
    };
    let one_side = |uses: &str| {
        vec![
            file("K.java", K, K_THROWS, K),
            file("U.java", U, uses, U),
        ]
    };
    no_finding(vec![
        (
            "the thrower's side has such a lambda",
            own(&empty, one, &two.replace("    Runnable a() { return () -> K.m(); }\n", "")),
        ),
        (
            "the thrower's side has such a reference",
            own(
                &empty,
                &to_reference(one),
                &to_reference(&two).replace("    Runnable a() { return K::m; }\n", ""),
            ),
        ),
        ("a lambda in base", own(one, one, &one.replace("int y;", "int z;"))),
        ("a lambda in base and a new one", own(one, one, &two)),
        (
            "a reference in base",
            own(
                &to_reference(one),
                &to_reference(one),
                &to_reference(one).replace("int y;", "int z;"),
            ),
        ),
        ("the exception is in base", already(one)),
        (
            "the exception is in base, a reference",
            already(&to_reference(one)),
        ),
        ("both on one side", one_side(one)),
        ("both on one side, a reference", one_side(&to_reference(one))),
    ]);
}

/// A dropped exception and a `try` with a lambda or reference stay unclear.
#[test]
fn a_dropped_exception_is_still_unclear_with_a_lambda() {
    let catches = |text: &str| {
        let uses =
            format!("class U {{\nvoid f() {{\ntry {{\n{text}\n}} catch (java.io.IOException e) {{ }}\n}}\n}}\n");
        vec![
            file("K.java", K_THROWS, K, K_THROWS),
            file("U.java", U, U, &uses),
        ]
    };
    let inside = "class U {\nvoid f() {\nRunnable r = () -> {\ntry { K.m(); } catch (java.io.IOException e) { }\n};\n}\n}\n";
    no_finding(vec![
        ("a lambda", catches("K.m();\nRunnable r = () -> K.m();")),
        ("a reference", catches("K.m();\nRunnable r = K::m;")),
        (
            "a try in a lambda",
            vec![
                file("K.java", K_THROWS, K, K_THROWS),
                file("U.java", U, U, inside),
            ],
        ),
    ]);
}
