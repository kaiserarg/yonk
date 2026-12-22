//! Exercise same-statement merges through the public file merger.
use proptest::{strategy::ValueTree, test_runner::TestRunner};
use std::path::Path;
use yonk_core::{line, merge_files, MergeOptions, MergeOutcome};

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

const PATHS: [&str; 3] = ["x.ts", "x.py", "x.go"];
type Args = Vec<String>;
type Case = [String; 3];

fn file(path: &str, args: &str) -> String {
    match path {
        "x.ts" => format!("function f() {{\n    return call({args});\n}}\nfunction g() {{ return 0; }}\n"),
        "x.py" => format!("def f():\n    return call({args})\n\ndef g():\n    return 0\n"),
        _ => format!("package p\n\nfunc f() int {{\n    return call({args})\n}}\nfunc g() int {{ return 0 }}\n"),
    }
}

fn merge(path: &str, b: &str, o: &str, t: &str) -> Option<String> {
    match merge_files(Path::new(path), b, o, t, &MergeOptions::default()).unwrap() {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

fn check(case: &Case, identities: bool, clean: impl Fn(&str)) {
    for path in PATHS {
        let [b, o, t] = case.each_ref().map(|a| file(path, a));
        if identities {
            for x in [&o, &t] {
                for (l, r) in [(x, &b), (&b, x), (x, x)] {
                    assert_eq!(merge(path, &b, l, r).as_ref(), Some(x));
                }
            }
        }
        let left = merge(path, &b, &o, &t);
        let right = merge(path, &b, &t, &o);
        assert_eq!(left.is_some(), right.is_some(), "{path} {case:?}");
        for result in [left, right].into_iter().flatten() {
            let args = result
                .split_once("call(")
                .unwrap()
                .1
                .split_once(')')
                .unwrap()
                .0;
            assert_eq!(result, file(path, args));
            clean(args);
        }
    }
}

fn conflict(case: Case) {
    check(&case, false, |s| panic!("clean {s} for {case:?}"));
}

// A different namespace for each side and edit keeps values unique even
// after moves. Numbers use distinct hundreds prefixes for the same reason.
fn arg(kind: u8, p: &str, i: usize) -> String {
    match kind {
        0 => format!("{p}{i}"),
        1 => format!(
            "{}{i}",
            match p {
                "b" => 100,
                "o" => 200,
                _ => 300,
            }
        ),
        2 => format!("\"{p}{i}\""),
        3 => format!("{p}{i}x + {p}{i}y"),
        _ => format!("{p}{i}x.{p}{i}y"),
    }
}

fn base() -> impl Strategy<Value = Args> {
    prop::collection::vec(0u8..5, 2..7).prop_map(|v| {
        v.into_iter()
            .enumerate()
            .map(|(i, k)| arg(k, "b", i))
            .collect()
    })
}
type Edit = (u8, usize, usize, u8);

fn edited(mut a: Args, p: &str, edits: Vec<Edit>) -> String {
    for (n, (op, index, dest, k)) in edits.into_iter().enumerate() {
        let i = index % a.len();
        let new = arg(k, p, n);
        match op {
            0 if a.len() > 1 => {
                a.remove(i);
            }
            1 => a.insert(index % (a.len() + 1), new),
            2 => {
                let x = a.remove(i);
                a.insert(dest % (a.len() + 1), x);
            }
            3 if a[i].contains(['+', '.']) => {
                let sep = if a[i].contains('+') { " + " } else { "." };
                let (l, r) = a[i].split_once(sep).unwrap();
                a[i] = if dest % 2 == 0 {
                    format!("{p}{n}{sep}{r}")
                } else {
                    format!("{l}{sep}{p}{n}")
                };
            }
            _ => a[i] = new,
        }
    }
    a.join(", ")
}

fn calls() -> impl Strategy<Value = Case> {
    let edits = || prop::collection::vec((0u8..5, 0usize..7, 0usize..7, 0u8..5), 1..3);
    (base(), edits(), edits())
        .prop_map(|(a, o, t)| [a.join(", "), edited(a.clone(), "o", o), edited(a, "t", t)])
}

fn tokens(args: &str) -> Vec<&str> {
    let mut v: Vec<_> = args
        .split([',', ' ', '+', '.'])
        .filter(|s| !s.is_empty())
        .collect();
    v.sort_unstable();
    v
}

fn lists() -> impl Strategy<Value = Case> {
    let inserts = || prop::collection::vec(0usize..6, 1..3);
    (3usize..7, inserts(), inserts()).prop_map(|(n, o, t)| {
        let render = |p: &str, ins: Vec<usize>| {
            let mut items = ["a", "b", "c", "d", "e", "f"][..n]
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>();
            for (j, i) in ins.into_iter().enumerate() {
                items.push(format!("{}{p}{j}", ['A', 'a', 'b', 'c', 'd', 'e'][i % n]));
            }
            items.sort();
            format!("\"Valid options: {}. See docs.\"", items.join(", "))
        };
        [render("", vec![]), render("o", o), render("t", t)]
    })
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn clean_keeps_every_edit(
        case in calls(),
    ) {
        let [b, o, t] = case.each_ref().map(|a| tokens(a));
        // Keep base tokens surviving on both sides and all fresh tokens.
        // Compare sorted vectors so a duplicated token also fails.
        let mut expected: Vec<_> = o
            .iter()
            .filter(|x| t.contains(x) || !b.contains(x))
            .chain(t.iter().filter(|x| !b.contains(x)))
            .copied()
            .collect();
        expected.sort_unstable();
        check(&case, true, |s| assert_eq!(tokens(s), expected, "{case:?}"));
    }

    #[test]
    fn same_argument_never_clean(
        mut a in base(),
        i in 0usize..6,
        k in 0u8..5,
        sep in prop_oneof![Just("."), Just(" + ")],
    ) {
        let i = i % a.len();
        let mut with = |s: String| {
            a[i] = s;
            a.join(", ")
        };
        let b = with(arg(k, "b", i));
        conflict([b, with(arg(k, "o", i)), with(arg(k, "t", i))]);
        conflict([
            with(format!("x{sep}y")),
            with(format!("ours{sep}y")),
            with(format!("x{sep}theirs")),
        ]);
    }

    #[test]
    fn removed_identifier_reused_never_clean(
        mut a in base(),
        i in 0usize..6,
        j in 1usize..6,
        drop_arg in any::<bool>(),
        insert in any::<bool>(),
    ) {
        let i = i % a.len();
        let j = (i + 1 + (j - 1) % (a.len() - 1)) % a.len();
        a[i] = "old".into();
        let mut o = a.clone();
        if drop_arg {
            o.remove(i);
        } else {
            o[i] = "new_name".into();
        }
        let mut t = a.clone();
        if insert {
            t.insert(j, "old".into());
        } else {
            t[j] = "old".into();
        }
        conflict([a, o, t].map(|v| v.join(", ")));
    }

    #[test]
    fn shared_insert_not_duplicated(
        a in base(),
        i in 0usize..6,
        j in 1usize..6,
        drop_arg in any::<bool>(),
    ) {
        let i = i % a.len();
        let j = (i + 1 + (j - 1) % (a.len() - 1)) % a.len();
        let mut t = a.clone();
        t.insert(i + 1, "shared".into());
        let mut o = t.clone();
        let j = j + usize::from(j > i);
        if drop_arg {
            o.remove(j);
        } else {
            o[j] = "changed".into();
        }
        let case = [a, o, t].map(|v| v.join(", "));
        check(&case, false, |s| {
            assert_eq!(tokens(s), tokens(&case[1]), "{case:?}")
        });
    }

    #[test]
    fn string_list_items(
        case in lists(),
    ) {
        let items = |s: &String| {
            s.strip_prefix("\"Valid options: ")
                .unwrap()
                .strip_suffix(". See docs.\"")
                .unwrap()
                .split(", ")
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let mut expected = items(&case[1]);
        expected.extend(items(&case[2]));
        expected.sort();
        expected.dedup();
        check(&case, true, |s| {
            assert_eq!(
                s,
                format!("\"Valid options: {}. See docs.\"", expected.join(", "))
            )
        });
        let b = &case[0];
        conflict([
            b.clone(),
            b.replace(", b,", ", ours,"),
            b.replace(", b,", ", theirs,"),
        ]);
    }

    #[test]
    fn damaged_inputs(
        case in prop_oneof![calls(), lists()],
        cut in 0usize..160,
        garbage in prop::collection::vec(prop::sample::select(vec!["\"", "'", "`", "/*", "\"\"\"", "\\", "é", "\r\n"]), 1..12),
    ) {
        for path in PATHS {
            let files = case.each_ref().map(|a| file(path, a));
            for i in 0..3 {
                let mut damaged = files.each_ref().map(String::as_str);
                let prefix: String = files[i]
                    .chars()
                    .take(cut % files[i].chars().count())
                    .collect();
                for bad in [&prefix, &format!("{prefix}{}", garbage.concat())] {
                    damaged[i] = bad;
                    let [b, o, t] = damaged;
                    merge(path, b, o, t);
                }
            }
        }
    }

}

#[test]

fn generator_reaches_the_merger() {
    let mut runner = TestRunner::new(config());
    for strategy in [calls().boxed(), lists().boxed()] {
        let mut counts = [0; 3];
        for _ in 0..256 {
            let case = strategy.new_tree(&mut runner).unwrap().current();
            for (path, count) in PATHS.into_iter().zip(&mut counts) {
                let [b, o, t] = case.each_ref().map(|a| file(path, a));
                if line::merge_lines(&b, &o, &t, &Default::default()).conflicts > 0
                    && merge(path, &b, &o, &t).is_some()
                {
                    *count += 1;
                }
            }
        }
        assert!(counts.iter().all(|n| *n >= 10), "{counts:?}");
    }
}
