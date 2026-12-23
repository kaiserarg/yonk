//! Independent whole-file oracles for version constants and split versions.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::cell::Cell;
use yonk_core::{
    line::{merge_lines_with_options, DiffAlgorithm, Labels},
    merge_files,
    structured::{bump::BumpPolicy, with_bump_policy},
    MergeOptions, MergeOutcome,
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
const POLICIES: [BumpPolicy; 2] = [BumpPolicy::Higher, BumpPolicy::Conflict];
fn run(path: &str, [b, o, t]: [&str; 3], policy: BumpPolicy) -> Option<String> {
    match with_bump_policy(policy, || {
        merge_files(path.as_ref(), b, o, t, &MergeOptions::default()).unwrap()
    })
    .0
    {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

fn git_conflicts([b, o, t]: [&str; 3]) -> bool {
    [DiffAlgorithm::Myers, DiffAlgorithm::Histogram]
        .into_iter()
        .all(|diff_algorithm| {
            !merge_lines_with_options(
                b,
                o,
                t,
                &Labels::default(),
                &yonk_core::line::MergeOptions {
                    diff_algorithm,
                    ..Default::default()
                },
            )
            .is_clean()
        })
}

fn check(path: &str, [b, o, t]: [&str; 3], policy: BumpPolicy, expected: Option<String>) -> bool {
    for x in [o, t] {
        for input in [[b, x, b], [b, b, x], [b, x, x]] {
            assert_eq!(run(path, input, policy).as_deref(), Some(x));
        }
    }
    let result = run(path, [b, o, t], policy);
    assert_eq!(result, run(path, [b, t, o], policy));
    if result.is_some() {
        assert_eq!(result, expected, "{path} {policy:?}");
    }
    result.is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct V {
    nums: [u64; 3],
    stage: u8,
}
impl V {
    fn value(self, path: &str) -> String {
        let [a, b, c] = self.nums;
        let prefix = if path == "a.go" { "v" } else { "" };
        let suffix = if path == "a.py" {
            [".dev", "rc1", ""]
        } else {
            ["-dev", "-rc.1", ""]
        };
        format!("{prefix}{a}.{b}.{c}{}", suffix[self.stage as usize])
    }
    fn edit(self, op: u8, random: Self) -> Self {
        let [a, b, c] = self.nums;
        let nums = match op {
            0 => return self,
            1 => [a, b, c + 1],
            2 => [a, b + 1, 0],
            3 => [a + 1, 0, 0],
            4 => self.nums,
            5 => [a - 1, b, c],
            _ => return random,
        };
        Self { nums, stage: 2 }
    }
    fn parts(self) -> [u64; 3] {
        // Encode patch and its stage together: they occupy one line.
        let [a, b, c] = self.nums;
        [a, b, c * 3 + self.stage as u64]
    }
}
type Versions = [V; 3];
fn versions() -> impl Strategy<Value = Versions> {
    let v = (1u64..4, 0u64..3, 0u64..3, 0u8..3).prop_map(|(a, b, c, stage)| V {
        nums: [a, b, c],
        stage,
    });
    (
        v.clone(),
        v.clone(),
        v,
        0u8..7,
        0u8..7,
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(b, x, y, i, j, forward, swap)| {
            let (i, j) = if forward {
                (if b.stage < 2 && i % 2 == 0 { 4 } else { 1 }, 2 + j % 2)
            } else {
                (i, j)
            };
            let (o, t) = (b.edit(i, x), b.edit(j, y));
            if swap {
                [b, t, o]
            } else {
                [b, o, t]
            }
        })
}

fn pick([b, o, t]: Versions, is_version: bool, p: BumpPolicy) -> Option<V> {
    if o == t || t == b {
        return Some(o);
    }
    if o == b {
        return Some(t);
    }
    let (lo, hi) = (o.min(t), o.max(t));
    (is_version
        && p == BumpPolicy::Higher
        && lo > b
        && lo.nums[..2] == b.nums[..2]
        && hi.nums[..2] > b.nums[..2])
        .then_some(hi)
}

const STYLES: [(&str, &str); 6] = [
    ("a.py", "__version__ = \"@\""),
    ("a.py", "VERSION = '@'"),
    ("a.py", "__version__: str = \"@\""),
    ("a.js", "exports.version = '@';"),
    ("a.ts", "export const VERSION: string = \"@\";"),
    ("a.go", "package a\n\nconst Version = \"@\""),
];
fn companion(path: &str, name: &str, value: &str) -> String {
    let template = match path {
        "a.go" => "const # = \"@\"",
        "a.js" => "exports.# = '@';",
        "a.ts" => "export const #: string = \"@\";",
        _ => "# = \"@\"",
    };
    template.replace('#', name).replace('@', value)
}
#[derive(Debug, Clone, Copy)]
struct Context {
    broken: bool,
    edits: [bool; 2],
}

fn context() -> impl Strategy<Value = Context> {
    (0..5, any::<[bool; 2]>()).prop_map(|(n, edits)| Context {
        broken: n == 4,
        edits,
    })
}
impl Context {
    fn file(self, path: &str, constants: String, side: usize) -> String {
        let mut s = format!("{constants}\n");
        for (i, name) in ["first", "second"].into_iter().enumerate() {
            let n = usize::from(self.edits[i] && (side == i + 1 || side == 3));
            s += &match path {
                "a.py" => format!("\ndef {name}():\n    x = {n}\n    return x\n"),
                "a.go" => format!("\nfunc {name}() int {{\n x := {n}\n return x\n}}\n"),
                _ => format!("\nfunction {name}() {{\n const x = {n};\n return x;\n}}\n"),
            };
        }
        if self.broken {
            s += ") ]\n"
        }
        s
    }
}

#[test]
fn single_constant() {
    let counts = [const { Cell::new(0) }; STYLES.len()];
    let cases = (versions(), versions(), 0..4, context());
    TestRunner::new(config())
        .run(&cases, |(vs, mut other, n, ctx)| {
            if n != 0 {
                other = [other[0]; 3]
            }
            let [b, o, t] = vs;
            for (i, (path, template)) in STYLES.into_iter().enumerate() {
                let render = |v: V, w: V, k| {
                    ctx.file(
                        path,
                        format!(
                            "{}\n{}",
                            template.replace('@', &v.value(path)),
                            companion(path, ["api_version", "min_version"][i % 2], &w.value(path))
                        ),
                        k,
                    )
                };
                let files = [0, 1, 2].map(|k| render(vs[k], other[k], k));
                let input = files.each_ref().map(String::as_str);
                for p in POLICIES {
                    let expected = pick(vs, true, p)
                        .zip(pick(other, false, p))
                        .map(|(v, w)| render(v, w, 3));
                    if check(path, input, p, expected)
                        && !ctx.broken
                        && o != t
                        && o != b
                        && t != b
                        && git_conflicts(input)
                    {
                        counts[i].set(counts[i].get() + 1)
                    }
                }
            }
            Ok(())
        })
        .unwrap();
    for (style, count) in STYLES.iter().zip(counts) {
        assert!(count.get() > 0, "{style:?}")
    }
}

fn changed(b: V, v: V) -> [bool; 3] {
    [0, 1, 2].map(|i| b.parts()[i] != v.parts()[i])
}

fn split_versions() -> impl Strategy<Value = Versions> {
    versions().prop_map(|[b, o, t]| {
        let (x, y) = (changed(b, o), changed(b, t));
        // Git merges separated MAJOR and PATCH edits through unchanged MINOR.
        // merge.rs accepts that result before version_parts::split runs (yonk-s6b4).
        let major = [true, false, false];
        let patch = [false, false, true];
        if (x, y) == (major, patch) || (x, y) == (patch, major) {
            [b, o, o]
        } else {
            [b, o, t]
        }
    })
}

fn split_constants(v: V, typed: bool) -> String {
    let annotation = if typed { ": Final" } else { "" };
    let [a, m, c] = v.nums;
    let suffix = [".dev0", "rc1", ""][v.stage as usize];
    format!("MAJOR_VERSION{annotation} = {a}\nMINOR_VERSION{annotation} = {m}\nPATCH_VERSION{annotation} = \"{c}{suffix}\"")
}

#[test]
fn split_parts() {
    let resolved = Cell::new(0);
    let guarded = Cell::new(0);
    TestRunner::new(config())
        .run(
            &(split_versions(), context(), any::<bool>()),
            |([b, o, t], ctx, typed)| {
                let render = |v: V, k| ctx.file("a.py", split_constants(v, typed), k);
                let files = [render(b, 0), render(o, 1), render(t, 2)];
                let input = files.each_ref().map(String::as_str);
                let covers = |x: V, y: V| {
                    (0..3).all(|i| y.parts()[i] == b.parts()[i] || x.parts()[i] == y.parts()[i])
                };
                let expected = if covers(o, t) {
                    Some(render(o, 3))
                } else if covers(t, o) {
                    Some(render(t, 3))
                } else {
                    None
                };
                for p in POLICIES {
                    let clean = check("a.py", input, p, expected.clone());
                    if !ctx.broken && git_conflicts(input) {
                        if clean {
                            resolved.set(resolved.get() + 1)
                        } else if expected.is_none()
                            && (0..3).all(|i| !changed(b, o)[i] || !changed(b, t)[i])
                        {
                            guarded.set(guarded.get() + 1)
                        }
                    }
                }
                Ok(())
            },
        )
        .unwrap();
    assert!(resolved.get() > 0 && guarded.get() > 0)
}

#[test]
fn non_version_names_never_clean() {
    for (path, template) in STYLES {
        let values = [[1, 0, 0], [1, 0, 1], [2, 0, 0]].map(|nums| V { nums, stage: 2 }.value(path));
        let files = values
            .each_ref()
            .map(|v| format!("{}\n", template.replace('@', v)));
        check(
            path,
            files.each_ref().map(String::as_str),
            BumpPolicy::Conflict,
            None,
        );
        for name in ["api_version", "min_version"] {
            let header = if path == "a.go" { "package a\n\n" } else { "" };
            let files = values
                .each_ref()
                .map(|v| format!("{header}{}\n", companion(path, name, v)));
            for p in POLICIES {
                check(path, files.each_ref().map(String::as_str), p, None);
            }
        }
    }
}

fn garbage() -> impl Strategy<Value = String> {
    prop_oneof![5=>"[0-9.vV!+a-z_~^=>é-]{0,12}",1=>prop::sample::select(vec!["1!2.0","99999999999999999999.0","1.","v"]).prop_map(String::from)]
}

#[test]
fn garbage_values() {
    let cases = (prop::array::uniform3(garbage()), 0..STYLES.len());
    TestRunner::new(config())
        .run(&cases, |(values, style)| {
            let (path, template) = STYLES[style];
            let files = values.map(|v| format!("{}\n", template.replace('@', &v)));
            let [b, o, t] = files.each_ref().map(String::as_str);
            for p in POLICIES {
                let result = run(path, [b, o, t], p);
                prop_assert_eq!(&result, &run(path, [b, t, o], p));
                if let Some(s) = result {
                    prop_assert!(s == o || s == t)
                }
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn damaged_inputs() {
    let cases = (
        versions(),
        0..STYLES.len(),
        ".{0,14}",
        any::<usize>(),
        0..4,
        any::<bool>(),
    );
    TestRunner::new(config())
        .run(&cases, |(vs, style, noise, index, mode, split)| {
            let (path, template) = STYLES[style];
            let (path, files) = if split {
                ("a.py", vs.map(|v| split_constants(v, false)))
            } else {
                (
                    path,
                    vs.map(|v| format!("{}\n", template.replace('@', &v.value(path)))),
                )
            };
            let [b, o, t] = files.each_ref().map(String::as_str);
            let mut damaged = b.to_owned();
            let cut = index % (b.len() + 1); // Generated constants are ASCII.
            match mode {
                0 => damaged.truncate(cut),
                1 => damaged.insert_str(cut, &noise),
                2 => {
                    let line = b
                        .split_inclusive('\n')
                        .nth(index % b.lines().count())
                        .unwrap();
                    damaged.push_str(line)
                }
                _ => damaged.truncate(b.trim_end().len()),
            }
            for p in POLICIES {
                for input in [[damaged.as_str(), o, t], [b, &damaged, t], [b, o, &damaged]] {
                    run(path, input, p);
                }
            }
            Ok(())
        })
        .unwrap();
}
