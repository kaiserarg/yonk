//! Delete a class or suite while the other side edits it or its neighbour.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use proptest::{strategy::ValueTree, test_runner::TestRunner};
use std::path::Path;
use yonk_core::{
    line,
    merge::{merge_files_report, MergeOptions, MergeStrategy},
    parse::parse_entities,
    Language,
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

/// The file with every conflict block resolved to one side (ours when
/// `ours`), or `None` if the markers are malformed.
fn pick(text: &str, ours: bool) -> Option<String> {
    let mut out = String::new();
    // 0: outside a block, 1: ours section, 2: base section, 3: theirs.
    let mut state = 0;
    for line in text.split_inclusive('\n') {
        let marker = |c: &str| line.starts_with(&c.repeat(7));
        state = match state {
            0 if marker("<") => 1,
            1 if marker("|") => 2,
            1 | 2 if marker("=") => 3,
            3 if marker(">") => 0,
            0 if marker("|") || marker("=") || marker(">") => return None,
            s => {
                if s == 0 || (s == 1 && ours) || (s == 3 && !ours) {
                    out.push_str(line);
                }
                s
            }
        };
    }
    (state == 0).then_some(out)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    Ts,
    Py,
    Suite,
    Nested,
}
use Layout::*;
impl Layout {
    fn path(self) -> &'static Path {
        Path::new(match self {
            Ts => "gen.ts",
            Py => "gen.py",
            Suite | Nested => "gen.spec.ts",
        })
    }
    fn lang(self) -> Language {
        if self == Py {
            Language::Python
        } else {
            Language::TypeScript
        }
    }
    fn render(self, classes: &[Container]) -> String {
        let mut s = if self == Py {
            "def first(): pass\n\n\n"
        } else {
            "function first() {}\n\n"
        }
        .to_owned();
        let start = s.len();
        for c in classes {
            let n = &c.name;
            s += &match self {
                Ts => format!(
                    "class {n}{} {{\n",
                    if c.header { " extends Base" } else { "" }
                ),
                Py => format!("class {n}{}:\n", if c.header { "(Base)" } else { "" }),
                Suite | Nested => format!(
                    "describe('{n}', function ({}) {{\n",
                    if c.header { "done" } else { "" }
                ),
            };
            for (i, m) in c.members.iter().enumerate() {
                if i > 0 {
                    s.push('\n')
                }
                let name = &m.name;
                s += &match self {
                    Ts => format!("  {name}() {{\n"),
                    Py => format!("    def {name}(self):\n"),
                    Suite | Nested if m.nested => format!(
                        "  describe('{name}', function () {{\n    it('inner', function () {{\n"
                    ),
                    Suite | Nested => format!("  it('{name}', function () {{\n"),
                };
                let pad = if self == Py {
                    "        "
                } else if m.nested {
                    "      "
                } else {
                    "    "
                };
                for v in &m.body {
                    s += &if self == Py {
                        format!("{pad}v{v} = {v}\n")
                    } else {
                        format!("{pad}const v{v} = {v};\n")
                    };
                }
                s += &match self {
                    Py => "        return x\n".into(),
                    Ts => "    return x;\n  }\n".into(),
                    Suite | Nested if m.nested => "      return x;\n    });\n  });\n".into(),
                    Suite | Nested => String::from("    return x;\n  });\n"),
                };
            }
            if c.tail {
                s += "  stop(v999);\n"
            }
            s += match self {
                Ts => "}\n\n",
                Py => "\n\n",
                Suite | Nested => "});\n\n",
            };
        }
        if self == Nested {
            let inner = s.split_off(start);
            s += "describe('outer', function () {\n  setup();\n";
            for line in inner.split_inclusive('\n') {
                if line != "\n" {
                    s += "  ";
                }
                s += line;
            }
            s += "});\n\n";
        }
        s + if self == Py {
            "def last(): pass\n"
        } else {
            "function last() {}\n"
        }
    }
}
#[derive(Clone, Debug)]
struct Container {
    name: String,
    members: Vec<Member>,
    header: bool,
    tail: bool,
}
#[derive(Clone, Debug)]
struct Member {
    name: String,
    body: Vec<usize>,
    nested: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Edit {
    Add,
    Replace,
    Insert,
    Delete,
    Header,
    Rename,
    Tail,
    Other,
    Nothing,
}
use Edit::*;
#[derive(Debug)]
struct Case {
    layout: Layout,
    base: Vec<Container>,
    deleted: Vec<Container>,
    kept: Vec<Container>,
    target: usize,
    edit: Edit,
    neighbor: bool,
}
impl Case {
    fn outside(&self) -> bool {
        matches!(self.edit, Nothing | Other)
    }
    fn must_conflict(&self) -> bool {
        !self.outside() && self.edit != Delete
    }
    fn files(&self) -> [String; 3] {
        [&self.base, &self.deleted, &self.kept].map(|cs| self.layout.render(cs))
    }
}
/// Shapes where the deleting side also adding a member to the neighbouring
/// container hits a known bug: one side order takes the `Line(Ambiguous)`
/// fallback in `merge.rs`, which `deleted_parent` never sees. Bead yonk-2xz2
/// tracks these shapes. Edit the neighbour body there instead.
///
/// (B) Swapping sides turns a conflict clean. TS: base `C0 { m0 }`,
/// `C1 { m10, m11 }`; the deleter removes `C1` and adds `new200` to `C0`; the
/// keeper removes `m10`. Deleter ours conflicts, deleter theirs is clean.
/// Python and suites do the same.
///
/// (C) False clean. Suites: base `C0 { describe m0, it m1 }`,
/// `C1 { describe m0 }`; the deleter removes `C0` and adds `it new200` to `C1`;
/// the keeper adds `stop(v999);` to `C0`. Both orders are clean, with the
/// statement grafted onto `C1`.
///
/// (D) A conflict whose sides lose code or don't parse. TS: base `C0 { m0 }`,
/// `C1 { m0 }`; the deleter removes `C0` and adds `new200` to `C1`; the keeper
/// adds `extends Base` to `C0`. The block holds only the class header line, so
/// the keeper's pick is `C0`'s header over `C1`'s body. With `C1` deleted and
/// renamed by the keeper instead, neither pick parses.
fn addition_hides_bug(layout: Layout, len: usize, target: usize, edit: Edit) -> bool {
    let later = target > 0 && matches!(edit, Delete | Rename);
    match layout {
        Py => target > 0 && edit == Delete,
        Ts => {
            later
                || (len == 2
                    && target == 0
                    && matches!(edit, Add | Header | Insert | Rename | Replace))
        }
        Suite | Nested => {
            later
                || (!matches!(edit, Other | Nothing)
                    && (len, target) == if len == 2 { (2, 0) } else { (3, 1) })
        }
    }
}
fn cases() -> impl Strategy<Value = Case> {
    (
        prop_oneof![Just(Ts), Just(Py), Just(Suite), Just(Nested)],
        prop::collection::vec(prop::collection::vec(any::<bool>(), 1..5), 1..4),
        0usize..6,
        0usize..12,
        0..12,
        0..4,
        any::<bool>(),
    )
        .prop_map(|(layout, shape, k, j, kind, extra, reuse)| {
            let base: Vec<_> = shape
                .into_iter()
                .enumerate()
                .map(|(i, row)| Container {
                    name: format!("C{i}"),
                    header: false,
                    tail: false,
                    members: row
                        .into_iter()
                        .enumerate()
                        .map(|(m, nested)| Member {
                            name: format!("m{}", if reuse { m } else { i * 10 + m }),
                            body: vec![10 * i + m],
                            nested: matches!(layout, Suite | Nested) && nested,
                        })
                        .collect(),
                })
                .collect();
            let len = base.len();
            let target = k % len;
            let mut kept = base.clone();
            let c = &mut kept[target];
            let count = c.members.len();
            let member = j % count;
            let edit = match kind {
                0..=2 => Add,
                3 => Replace,
                4 => Insert,
                5 if count > 1 => Delete,
                6 => Header,
                7 => Rename,
                8 if matches!(layout, Suite | Nested) => Tail,
                9..=10 if len > 1 => Other,
                11 => Nothing,
                _ => Replace,
            };
            let new_member = |v| Member {
                name: format!("new{v}"),
                body: vec![v],
                nested: false,
            };
            match edit {
                Add => c
                    .members
                    .insert(if kind == 0 { member } else { count }, new_member(100)),
                Replace => c.members[member].body[0] = 101,
                Insert => c.members[member].body.insert(j % 2, 102),
                Delete => {
                    c.members.remove(member);
                }
                Header => c.header = true,
                Rename => c.name = "Renamed".into(),
                Tail => c.tail = true,
                Other => {
                    let other = &mut kept[(target + 1) % len];
                    if j % 2 == 0 {
                        other.header = true
                    } else {
                        other.members[0].body[0] = 103
                    }
                }
                Nothing => (),
            }
            let mut deleted = base.clone();
            // Bead yonk-2xz2 (A): three suites, the middle one deleted beside an edit
            // in the first, `stop(v999)` or a test added to the middle one
            // merges clean through `Line(Ambiguous)`, grafted onto the first.
            //   base: suites C0, C1 (holding a nested describe), C2
            //   deleter: removes C1, adds `const v201` to C0's test
            //   keeper: adds `stop(v999);` or `it('new100', ..)` to C1's end
            let grafts = matches!(layout, Suite | Nested)
                && len == 3
                && target == 1
                && matches!(edit, Tail | Add);
            // Deleter-side neighbour edits in nested suites also fall under yonk-2xz2.
            let neighbor = layout != Nested
                && !grafts
                && extra >= 2
                && len > if edit == Other { 2 } else { 1 };
            if neighbor {
                let prev = &mut deleted[(target + len - 1) % len];
                if extra == 2 && !addition_hides_bug(layout, len, target, edit) {
                    prev.members.push(new_member(200))
                } else {
                    prev.members.last_mut().unwrap().body.push(201)
                }
            }
            deleted.remove(target);
            Case {
                layout,
                base,
                deleted,
                kept,
                target,
                edit,
                neighbor,
            }
        })
}
fn content(s: &str) -> Vec<&str> {
    s.lines().filter(|l| !l.trim().is_empty()).collect()
}
proptest! {
    #![proptest_config(config())]
    #[test]
    fn generated_files_parse(c in cases()) {
        check_generated_files_parse(c)?;
    }

    #[test]
    fn damaged_inputs(c in cases(), pos in any::<usize>(), junk in "[(){}\"'\x60:;é✓\\t\\n ]{1,40}") {
        check_damaged_inputs(c, pos, junk)?;
    }

    #[test]
    fn deleted_parent(c in cases()) {
        check_deleted_parent(c)?;
    }

}

fn check_generated_files_parse(c: Case) -> Result<(), TestCaseError> {
    for cs in [&c.base, &c.deleted, &c.kept] {
        let src = c.layout.render(cs);
        let entities = parse_entities(c.layout.lang(), &src).unwrap();
        for class in cs {
            for member in &class.members {
                prop_assert!(
                    entities.iter().any(|e| e.name.contains(&member.name)),
                    "{src}"
                );
            }
            prop_assert!(
                entities.iter().any(|e| e.name.contains(&class.name)),
                "{src}"
            );
        }
    }
    Ok(())
}

fn check_damaged_inputs(c: Case, pos: usize, junk: String) -> Result<(), TestCaseError> {
    let files = c.files();
    for i in 0..3 {
        let src = &files[i];
        let p = pos % (src.len() + 1);
        let mut inserted = src.clone();
        inserted.insert_str(p, &junk);
        let mut duplicate = src.clone();
        let start = src[..p].rfind('\n').map_or(0, |n| n + 1);
        duplicate.insert_str(
            start,
            src[start..]
                .split_inclusive('\n')
                .next()
                .unwrap_or_default(),
        );
        for bad in [&src[..p], &inserted, &duplicate] {
            let mut args = files.each_ref().map(String::as_str);
            args[i] = bad;
            let [b, o, t] = args;
            prop_assert!(
                yonk_core::merge_files(c.layout.path(), b, o, t, &MergeOptions::default()).is_ok(),
                "{args:?}"
            );
        }
    }
    Ok(())
}

fn check_deleted_parent(c: Case) -> Result<(), TestCaseError> {
    let [b, d, k] = c.files();
    let run = |o: &str, t: &str| {
        merge_files_report(c.layout.path(), &b, o, t, &MergeOptions::default()).unwrap()
    };
    for x in [&d, &k] {
        for r in [run(x, &b), run(&b, x), run(x, x)] {
            prop_assert!(
                r.outcome.conflicts() == 0 && r.outcome.text() == x,
                "{b}\n{d}\n{k}\n{r:?}"
            );
        }
    }
    let mut previous = None;
    for del_ours in [true, false] {
        let r = if del_ours { run(&d, &k) } else { run(&k, &d) };
        let ctx = format!(
            "base\n{b}deleted\n{d}kept\n{k}deleter ours {del_ours}\n{:?}\n{}",
            r.strategy,
            r.outcome.text()
        );
        let clean = r.outcome.conflicts() == 0;
        prop_assert!(
            previous.replace(clean).map_or(true, |p| p == clean),
            "{ctx}"
        );
        prop_assert!(!c.must_conflict() || !clean, "{ctx}");
        if c.outside() {
            let mut expected = c.kept.clone();
            if c.neighbor {
                let prev = (c.target + expected.len() - 1) % expected.len();
                expected[prev] = c.deleted[prev - usize::from(prev > c.target)].clone();
            }
            expected.remove(c.target);
            prop_assert!(
                clean && content(r.outcome.text()) == content(&c.layout.render(&expected)),
                "{ctx}"
            );
        } else if clean {
            prop_assert!(content(r.outcome.text()) == content(&d), "{ctx}");
        } else {
            if !c.neighbor && r.strategy == MergeStrategy::Entity {
                prop_assert_eq!(r.outcome.conflicts(), 1, "{}", ctx);
            }
            for (ours, want) in [(del_ours, &d), (!del_ours, &k)] {
                let Some(side) = pick(r.outcome.text(), ours) else {
                    return Err(TestCaseError::fail(ctx));
                };
                prop_assert!(parse_entities(c.layout.lang(), &side).is_ok(), "{ctx}");
                if !c.neighbor {
                    prop_assert!(&side == want, "{ctx}");
                } else if ours == del_ours {
                    for token in ["v200 =", "v201 ="] {
                        prop_assert!(!d.contains(token) || side.contains(token), "{ctx}");
                    }
                }
                prop_assert!(
                    side.contains("stop(v999)") == want.contains("stop(v999)"),
                    "{ctx}"
                );
                for class in [&c.base[c.target], &c.kept[c.target]] {
                    for v in class.members.iter().flat_map(|m| &m.body) {
                        let token = format!("v{v} =");
                        prop_assert!(side.contains(&token) == want.contains(&token), "{ctx}");
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn generator_reaches_the_merger() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let mut rescued = [0; 4];
    let mut caught = [0; 4];
    let mut grafts = 0;
    for _ in 0..256 {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        let [b, d, k] = c.files();
        let git = line::merge_lines(&b, &d, &k, &line::Labels::default());
        let r = merge_files_report(c.layout.path(), &b, &d, &k, &MergeOptions::default()).unwrap();
        let i = c.layout as usize;
        if r.outcome.conflicts() == 0 && !git.is_clean() {
            rescued[i] += 1;
        }
        if c.must_conflict() && r.strategy == MergeStrategy::Entity && r.outcome.conflicts() > 0 {
            caught[i] += 1;
            if git.is_clean() {
                grafts += 1;
            }
        }
    }
    eprintln!("rescued {rescued:?}, caught {caught:?}, grafts {grafts}");
    assert!(rescued.into_iter().chain(caught).all(|n| n > 0) && grafts > 0);
}
