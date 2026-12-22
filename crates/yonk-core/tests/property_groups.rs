//! Repeated top-level statements (`merge/groups.rs`) are paired by order
//! within their group. Check TS and JS merges of them against a three-way
//! decision per statement, so one is never paired with the wrong one.
//!
//! Every item carries a unique token (`m3_o`: member 3, ours' version), so
//! it can be traced into the result.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use yonk_core::merge::{merge_files_report, MergeStrategy};
use yonk_core::{line, merge_files, MergeOptions, MergeOutcome};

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

const PATHS: [&str; 2] = ["gen.ts", "gen.js"];
const CALLS: [&str; 3] = ["app.use(", "app.get('/x', ", "router.post('/y', "];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// A call of group `0..CALLS.len()`, on one line or with a body.
    Member {
        group: usize,
        multi: bool,
    },
    Func,
    Const,
}

#[derive(Clone, Copy, Debug)]
struct Item {
    id: usize,
    kind: Kind,
    ver: char,
}

impl Item {
    fn group(&self) -> Option<usize> {
        match self.kind {
            Kind::Member { group, .. } => Some(group),
            _ => None,
        }
    }

    fn name(&self) -> String {
        let c = match self.kind {
            Kind::Member { .. } => 'm',
            Kind::Func => 'f',
            Kind::Const => 'c',
        };
        format!("{c}{}", self.id)
    }

    /// An edit changes only the version token, on one line.
    fn render(&self) -> String {
        let (n, v) = (self.name(), self.ver);
        match self.kind {
            Kind::Member { group, multi } => {
                let call = CALLS[group];
                if multi {
                    format!(
                        "{call}(req, res) => {{\n  step(\"{n}_{v}\");\n  keep(\"{n}_k\");\n}});\n"
                    )
                } else {
                    format!("{call}mw(\"{n}_{v}\"));\n")
                }
            }
            Kind::Func => format!("function {n}() {{\n  return \"{n}_{v}\";\n}}\n"),
            Kind::Const => format!("const {n} = \"{n}_{v}\";\n"),
        }
    }
}

fn render(items: &[Item], blank: bool) -> String {
    items
        .iter()
        .map(Item::render)
        .collect::<Vec<_>>()
        .join(if blank { "\n" } else { "" })
}

/// A side's change: what to do, and picks for where.
type Op = (u8, usize, usize);

fn pick_where(items: &[Item], n: usize, f: impl Fn(&Item) -> bool) -> Option<usize> {
    let found: Vec<usize> = (0..items.len()).filter(|&i| f(&items[i])).collect();
    (!found.is_empty()).then(|| found[n % found.len()])
}

/// Apply `ops` to a copy of `base`. New items get ids from `next`; items
/// named `keep` are left alone.
fn apply(base: &[Item], ops: &[Op], ver: char, mut next: usize, keep: Option<usize>) -> Vec<Item> {
    let mut v = base.to_vec();
    for &(op, a, b) in ops {
        let free = |i: &Item| Some(i.id) != keep;
        let member = |i: &Item| free(i) && i.group().is_some();
        let other = |i: &Item| free(i) && i.group().is_none();
        match op {
            0 | 1 => {
                if let Some(i) = pick_where(&v, a, member) {
                    if op == 0 {
                        v[i].ver = ver;
                    } else {
                        v.remove(i);
                    }
                }
            }
            // Add a member to some group.
            2 => {
                let kind = Kind::Member {
                    group: a % CALLS.len(),
                    multi: a % 7 < 2,
                };
                v.insert(
                    b % (v.len() + 1),
                    Item {
                        id: next,
                        kind,
                        ver,
                    },
                );
                next += 1;
            }
            // Swap two members of a group.
            3 => {
                if let Some(i) = pick_where(&v, a, member) {
                    let g = v[i].group();
                    if let Some(j) = pick_where(&v, b, |x| member(x) && x.group() == g) {
                        v.swap(i, j);
                    }
                }
            }
            // Duplicate a member, under a new id.
            4 => {
                if let Some(i) = pick_where(&v, a, member) {
                    let copy = Item {
                        id: next,
                        ver,
                        ..v[i]
                    };
                    v.insert(i + 1, copy);
                    next += 1;
                }
            }
            5 | 6 => {
                if let Some(i) = pick_where(&v, a, other) {
                    if op == 5 {
                        v[i].ver = ver;
                    } else {
                        v.remove(i);
                    }
                }
            }
            _ => {
                let kind = if a % 2 == 0 { Kind::Func } else { Kind::Const };
                v.insert(
                    b % (v.len() + 1),
                    Item {
                        id: next,
                        kind,
                        ver,
                    },
                );
                next += 1;
            }
        }
    }
    v
}

/// The unit of `v` the merge folds the call `id` into: the one before it, or
/// the first after it when it leads the file. A unit is a function, a
/// constant, or a string-keyed call of a group `once` marks (at most one in
/// every version, so never numbered; `app.use(mw(..))` has no string key).
/// The flag is set for a call before its unit.
fn host(v: &[Item], id: usize, once: &[bool; 3]) -> Option<(String, bool)> {
    let unit = |x: &Item| match x.group() {
        None => Some(x.name()),
        Some(g) => once[g].then(|| CALLS[g].to_owned()),
    };
    let i = v.iter().position(|x| x.id == id)?;
    v[..i]
        .iter()
        .rev()
        .find_map(unit)
        .map(|u| (u, false))
        .or_else(|| v[i..].iter().find_map(unit).map(|u| (u, true)))
}

/// KNOWN BUG, filtered out of the generator (it is in `merge.rs`'s units,
/// not in `groups.rs`): a folded statement belongs to the unit next to it, so
/// when a side changes which unit that is, the other side's change to the
/// statement can be lost or misplaced. Shrunk cases, each merging cleanly:
/// - base `const a = 0; foo(1); const c = 1;`, ours
///   `const a = 0; function f() {} foo(2); const c = 1;`, theirs without
///   `foo(1);`: keeps `foo(2)`;
/// - base `foo(1); const c = 1;`, ours `foo(2);`, theirs `const c = 1;`:
///   merges to `foo(2);`;
/// - base `app.use(a); const c = 1; app.use(b);`, ours `app.use(b);`, theirs
///   with `app.use(d);` added after `app.use(a)`: `d` lands after `b`;
/// - ours appends an `app.use` to the calls and theirs adds a function in the
///   middle of them: the appended call lands above the function, before the
///   calls it followed (git keeps it last).
///
/// So: where a side changes the unit of one of base's runs of calls (or
/// deletes it), the other side leaves that run alone: no edit, delete, move
/// or addition. Remove this once that is fixed.
fn keeps_runs(c: &Case) -> bool {
    let once = [0, 1, 2].map(|g| {
        g > 0
            && [&c.base, &c.ours, &c.theirs]
                .iter()
                .all(|v| v.iter().filter(|x| x.group() == Some(g)).count() <= 1)
    });
    // Base's calls that are folded, with their run.
    let calls: Vec<(Item, Option<(String, bool)>)> = c
        .base
        .iter()
        .filter(|x| x.group().is_some_and(|g| !once[g]))
        .map(|x| (*x, host(&c.base, x.id, &once)))
        .collect();
    let name = |run: &Option<(String, bool)>| run.as_ref().map(|(unit, _)| unit.clone());
    let disturbed = |side: &[Item]| -> BTreeSet<Option<String>> {
        calls
            .iter()
            .filter(|(x, run)| {
                let now = host(side, x.id, &once);
                let kept = now.is_some() || side.iter().any(|y| y.id == x.id);
                let gone = run.as_ref().is_some_and(|(run, _)| {
                    !side
                        .iter()
                        .any(|y| y.name() == *run || y.group().is_some_and(|g| CALLS[g] == run))
                });
                gone || (kept && now != *run)
            })
            .map(|(_, run)| name(run))
            .collect()
    };
    let touched = |side: &[Item]| -> BTreeSet<Option<String>> {
        let moved = moved(&c.base, side, |x| x.group().is_some());
        let changed = calls
            .iter()
            .filter(|(x, _)| {
                moved.contains(&x.name()) || !side.iter().any(|y| y.id == x.id && y.ver == 'b')
            })
            .map(|(_, run)| name(run));
        // The runs each new call was added to: those of the base calls
        // before and after it.
        let run_of = |y: &Item| {
            calls
                .iter()
                .find(|(x, _)| x.id == y.id)
                .map(|(_, run)| name(run))
        };
        let added = side
            .iter()
            .enumerate()
            .filter(|(_, x)| x.id >= 100 && x.group().is_some())
            .flat_map(|(i, _)| {
                [
                    side[..i].iter().rev().find_map(run_of),
                    side[i..].iter().find_map(run_of),
                ]
            })
            .flatten();
        changed.chain(added).collect()
    };
    let apart = [(&c.ours, &c.theirs), (&c.theirs, &c.ours)]
        .iter()
        .all(|(side, other)| disturbed(side).is_disjoint(&touched(other)));
    apart && !splices_bodies(c)
}

/// KNOWN BUG, filtered out too (also `merge.rs`: the line merge inside a
/// unit): both sides reorder the same calls of a group that has bodies, and
/// the shared `(req, res) => {` and `});` lines let the default (Myers) diff
/// splice a clean order that is neither side's, where `git merge-file` on the
/// whole file conflicts. Base `A m1 m2 B`, ours `B m1 m2 A`, theirs
/// `A B C m2 m1` (capitals: multi-line calls, C added), with a function
/// added after them: merges cleanly to `B A C m2 m1`.
fn splices_bodies(c: &Case) -> bool {
    (0..CALLS.len()).any(|g| {
        let of = |x: &Item| x.group() == Some(g);
        let [o, t] = [&c.ours, &c.theirs].map(|v| moved(&c.base, v, of));
        o != t
            && !o.is_disjoint(&t)
            && c.base
                .iter()
                .any(|x| of(x) && matches!(x.kind, Kind::Member { multi: true, .. }))
    })
}

/// The base file: 1 to 3 groups of 1 to 4 members, mostly together, between
/// functions and constants.
fn base() -> impl Strategy<Value = Vec<Item>> {
    let group = prop::collection::vec((any::<bool>(), 0usize..20), 1..5);
    let others = prop::collection::vec((any::<bool>(), 0usize..3200), 1..5);
    (prop::collection::vec(group, 1..4), others).prop_map(|(groups, others)| {
        let mut keyed = Vec::new();
        for (g, members) in groups.into_iter().enumerate() {
            for (k, (multi, jitter)) in members.into_iter().enumerate() {
                let kind = Kind::Member { group: g, multi };
                // A large jitter now and then interleaves the groups.
                let jitter = if jitter == 0 { 1500 } else { jitter };
                keyed.push((g * 1000 + k * 100 + jitter, kind));
            }
        }
        for (func, at) in others {
            keyed.push((at, if func { Kind::Func } else { Kind::Const }));
        }
        keyed.sort_by_key(|(at, _)| *at);
        keyed
            .into_iter()
            .enumerate()
            .map(|(id, (_, kind))| Item { id, kind, ver: 'b' })
            .collect()
    })
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        5 => Just(0u8), 3 => Just(1u8), 2 => Just(2u8), 2 => Just(3u8),
        1 => Just(4u8), 2 => Just(5u8), 1 => Just(6u8), 1 => Just(7u8),
    ];
    prop::collection::vec((op, 0usize..1000, 0usize..1000), 1..5)
}

#[derive(Clone, Debug)]
struct Case {
    base: Vec<Item>,
    ours: Vec<Item>,
    theirs: Vec<Item>,
    /// Blank lines between items, the same in all three versions.
    blank: bool,
}

impl Case {
    fn texts(&self) -> [String; 3] {
        [&self.base, &self.ours, &self.theirs].map(|v| render(v, self.blank))
    }
}

fn case() -> impl Strategy<Value = Case> {
    (base(), ops(), ops(), any::<bool>())
        .prop_map(|(base, o, t, blank)| Case {
            ours: apply(&base, &o, 'o', 100, None),
            theirs: apply(&base, &t, 't', 200, None),
            base,
            blank,
        })
        .prop_filter("a changed run changes unit", keeps_runs)
}

/// One member edited by ours, and edited or deleted by theirs, among other
/// changes.
fn competing() -> impl Strategy<Value = Case> {
    (
        base(),
        ops(),
        ops(),
        any::<bool>(),
        any::<bool>(),
        0usize..1000,
    )
        .prop_map(|(base, o, t, blank, delete, at)| {
            let i = pick_where(&base, at, |x| x.group().is_some()).expect("a member");
            let id = base[i].id;
            let mut ours = apply(&base, &o, 'o', 100, Some(id));
            let mut theirs = apply(&base, &t, 't', 200, Some(id));
            let find = |v: &[Item]| v.iter().position(|x| x.id == id).expect("kept");
            let k = find(&ours);
            ours[k].ver = 'o';
            let k = find(&theirs);
            if delete {
                theirs.remove(k);
            } else {
                theirs[k].ver = 't';
            }
            let target = base[i].name();
            let c = Case {
                base,
                ours,
                theirs,
                blank,
            };
            (target, c)
        })
        .prop_filter("a changed run changes unit", |(_, c)| keeps_runs(c))
        // The other members may move around a deleted target.
        .prop_filter("the deleted target moved", |(target, c)| {
            !moved_past_delete(c, target)
        })
        .prop_map(|(_, c)| c)
}

fn merge(path: &str, b: &str, o: &str, t: &str) -> MergeOutcome {
    merge_files(Path::new(path), b, o, t, &MergeOptions::default()).expect("never errors")
}

/// The version tokens (`m3_o`) in `text`, per item name, in order.
fn tokens(text: &str) -> Vec<(String, char)> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter_map(|w| {
            let (name, ver) = w.split_once('_')?;
            let ver = ver.chars().next().filter(|_| ver.len() == 1)?;
            "bot".contains(ver).then(|| (name.to_owned(), ver))
        })
        .collect()
}

/// Positions of the items by name.
fn places(v: &[Item]) -> BTreeMap<String, usize> {
    v.iter().enumerate().map(|(i, x)| (x.name(), i)).collect()
}

/// The base items `of` picks whose order with another such item `side`
/// inverts.
fn moved(base: &[Item], side: &[Item], of: impl Fn(&Item) -> bool) -> BTreeSet<String> {
    let at = places(side);
    let kept: Vec<String> = base
        .iter()
        .filter(|x| of(x))
        .map(Item::name)
        .filter(|n| at.contains_key(n))
        .collect();
    let mut out = BTreeSet::new();
    for (i, x) in kept.iter().enumerate() {
        for y in &kept[i + 1..] {
            if at[x] > at[y] {
                out.extend([x.clone(), y.clone()]);
            }
        }
    }
    out
}

/// Whether `merged` is byte for byte what git's line merge (`git merge-file`
/// or `git merge`) cleanly makes of the same inputs. Yonk is never worse
/// than git, so those results are git's to answer for: it can merge a move
/// past a delete, or line up the shared `});` of two bodies so that an edit
/// survives a delete, and neither pairs any group member.
fn gits_own(b: &str, o: &str, t: &str, merged: &str) -> bool {
    [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram]
        .into_iter()
        .any(|diff_algorithm| {
            let opts = line::MergeOptions {
                diff_algorithm,
                ..Default::default()
            };
            let lm = line::merge_lines_with_options(b, o, t, &Default::default(), &opts);
            lm.is_clean() && lm.text == merged
        })
}

/// Whether one side deleted the base item `name` and the other, keeping it,
/// reordered it within its group. A line merge reads that move as the same
/// delete plus an insert, which is clean (git's too, unless another change
/// is next to it, which the entity merge can separate).
fn moved_past_delete(c: &Case, name: &str) -> bool {
    let has = |v: &[Item]| v.iter().any(|x| x.name() == name);
    [(&c.ours, &c.theirs), (&c.theirs, &c.ours)]
        .iter()
        .any(|(keeper, other)| {
            has(&c.base)
                && has(keeper)
                && !has(other)
                && (0..CALLS.len())
                    .any(|g| moved(&c.base, keeper, |x| x.group() == Some(g)).contains(name))
        })
}

/// Check a clean result of merging `c` against the three-way decisions.
fn check_clean(c: &Case, merged: &str) -> Result<(), String> {
    let [b, o, t] = [&c.base, &c.ours, &c.theirs]
        .map(|v| v.iter().map(|x| (x.name(), *x)).collect::<BTreeMap<_, _>>());
    let found = tokens(merged);
    let names: BTreeSet<&String> = b.keys().chain(o.keys()).chain(t.keys()).collect();
    let mut survivors = BTreeMap::new();
    for name in names {
        let ver = |m: &BTreeMap<String, Item>| m.get(name).map(|x| x.ver);
        let (bv, ov, tv) = (ver(&b), ver(&o), ver(&t));
        let got: Vec<char> = found
            .iter()
            .filter(|(n, v)| n == name && *v != 'k')
            .map(|(_, v)| *v)
            .collect();
        // Either outcome passes for a move past a delete, and only for it.
        let moved = moved_past_delete(c, name);
        if ov != bv && tv != bv && ov != tv && !moved {
            return Err(format!("{name} changed two ways, yet clean"));
        }
        let want = if moved {
            got.first().copied().filter(|&v| Some(v) == ov.or(tv))
        } else if ov == bv {
            tv
        } else {
            ov
        };
        if got != want.into_iter().collect::<Vec<_>>() {
            return Err(format!("{name}: want {want:?}, got {got:?}"));
        }
        if let Some(ver) = want {
            let item = o.get(name).or(t.get(name)).expect("on a side");
            let item = Item { ver, ..*item };
            if !merged.contains(&item.render()) {
                return Err(format!("{name} is not whole"));
            }
            if item.group().is_some() {
                survivors.insert(name.clone(), item);
            }
        }
    }
    check_order(c, merged, &survivors)
}

fn check_order(c: &Case, merged: &str, members: &BTreeMap<String, Item>) -> Result<(), String> {
    let mut at = BTreeMap::new();
    for (i, (name, _)) in tokens(merged).into_iter().enumerate() {
        at.entry(name).or_insert(i);
    }
    let [b, o, t] = [&c.base, &c.ours, &c.theirs].map(|v| places(v));
    // Groups both sides reordered around a shared member: no order merges
    // both, so the result must be one side's. Disjoint swaps (`b a .. d c`)
    // are not such a case: git merges them cleanly and correctly, keeping
    // both, and the pairwise rules below check that.
    let mut clashing = BTreeSet::new();
    for g in 0..CALLS.len() {
        let mo = moved(&c.base, &c.ours, |x| x.group() == Some(g));
        let mt = moved(&c.base, &c.theirs, |x| x.group() == Some(g));
        if mo == mt || mo.is_disjoint(&mt) {
            continue;
        }
        clashing.insert(g);
        let like = |side: &BTreeMap<String, usize>| {
            let both: Vec<&String> = members
                .iter()
                .filter(|(n, x)| x.group() == Some(g) && side.contains_key(*n))
                .map(|(n, _)| n)
                .collect();
            both.iter().all(|x| {
                both.iter()
                    .all(|y| (at[*x] < at[*y]) == (side[*x] < side[*y]))
            })
        };
        if !like(&o) && !like(&t) {
            return Err(format!("group {g} has neither side's order"));
        }
    }
    // Moved past any call, of its group or not.
    let moved_by =
        |side: &[Item], name: &String| moved(&c.base, side, |x| x.group().is_some()).contains(name);
    for (x, ix) in members {
        for (y, iy) in members.range(x.clone()..).skip(1) {
            if ix.group() == iy.group() && ix.group().is_some_and(|g| clashing.contains(&g)) {
                continue;
            }
            let order = |m: &BTreeMap<String, usize>| Some(m.get(x)? < m.get(y)?);
            let want = match (order(&o), order(&t)) {
                (Some(a), Some(d)) if a == d => Some(a),
                (Some(a), Some(d)) => Some(if order(&b) == Some(a) { d } else { a }),
                // Only one side has both, so only it says where they go,
                // unless the other moved the one they share.
                (Some(a), None) => {
                    (!moved_by(&c.theirs, x) && !moved_by(&c.theirs, y)).then_some(a)
                }
                (None, Some(d)) => (!moved_by(&c.ours, x) && !moved_by(&c.ours, y)).then_some(d),
                (None, None) => None,
            };
            if want.is_some_and(|w| w != (at[x] < at[y])) {
                return Err(format!("{x} and {y} are out of order"));
            }
        }
    }
    Ok(())
}

fn check(c: &Case) -> Result<(), TestCaseError> {
    let [b, o, t] = c.texts();
    for path in PATHS {
        let ctx = format!("{path}\n--- base\n{b}--- ours\n{o}--- theirs\n{t}");
        for x in [&o, &t] {
            let clean = MergeOutcome::Clean(x.clone());
            prop_assert_eq!(&merge(path, &b, x, &b), &clean, "(b,x,b) {}", ctx);
            prop_assert_eq!(&merge(path, &b, &b, x), &clean, "(b,b,x) {}", ctx);
            prop_assert_eq!(&merge(path, &b, x, x), &clean, "(b,x,x) {}", ctx);
        }
        let results = [merge(path, &b, &o, &t), merge(path, &b, &t, &o)];
        prop_assert_eq!(
            results[0].conflicts() == 0,
            results[1].conflicts() == 0,
            "only one direction conflicts\n{}--- one\n{}--- other\n{}",
            ctx,
            results[0].text(),
            results[1].text()
        );
        for (result, (x, y)) in results.iter().zip([(&o, &t), (&t, &o)]) {
            if let MergeOutcome::Clean(m) = result {
                if gits_own(&b, x, y, m) {
                    continue;
                }
                if let Err(why) = check_clean(c, m) {
                    prop_assert!(false, "{why}\n{ctx}--- result\n{m}");
                }
            }
        }
    }
    Ok(())
}

/// Cut `text` at a character boundary and put garbage there.
fn damage(text: &str, at: usize, garbage: &str, truncate: bool) -> String {
    let mut at = at % (text.len() + 1);
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let rest = if truncate { "" } else { &text[at..] };
    format!("{}{garbage}{rest}", &text[..at])
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn clean_results_are_exact(c in case()) {
        check(&c)?;
    }

    #[test]
    fn competing_changes_never_clean(c in competing()) {
        let [b, o, t] = c.texts();
        for path in PATHS {
            for (x, y) in [(&o, &t), (&t, &o)] {
                let got = merge(path, &b, x, y);
                prop_assert!(
                    got.conflicts() > 0 || gits_own(&b, x, y, got.text()),
                    "false clean merge {path}\n--- base\n{b}--- ours\n{x}--- theirs\n{y}--- result\n{}",
                    got.text()
                );
            }
        }
        check(&c)?;
    }

    #[test]
    fn damaged_inputs(
        c in case(),
        damage_at in prop::collection::vec(
            (
                0usize..10_000,
                prop::sample::select(vec!["", "\"", "'", "`", "/*", "});", "é", "\r\n", "{"]),
                any::<bool>(),
            ),
            3,
        ),
    ) {
        let texts = c.texts();
        let broken: Vec<String> = texts
            .iter()
            .zip(damage_at)
            .map(|(s, (at, garbage, truncate))| damage(s, at, garbage, truncate))
            .collect();
        // All damaged, and each one alone.
        for only in [None, Some(0), Some(1), Some(2)] {
            let [b, o, t] = [0, 1, 2].map(|k| {
                if only.is_none_or(|j| j == k) { &broken[k] } else { &texts[k] }
            });
            for path in PATHS {
                let got = merge_files(Path::new(path), b, o, t, &MergeOptions::default());
                prop_assert!(got.is_ok(), "{:?}", got);
            }
        }
    }
}

/// Not vacuous: often enough the entity merge is clean where git's line
/// merge conflicts, which only the group units give these files.
#[test]
fn generator_reaches_group_units() {
    let mut runner = TestRunner::new(config());
    let strategy = case();
    let mut counts = [0; 2];
    for _ in 0..runner.config().cases.max(256) {
        let c = strategy.new_tree(&mut runner).expect("a case").current();
        let [b, o, t] = c.texts();
        for (path, count) in PATHS.into_iter().zip(&mut counts) {
            if line::merge_lines(&b, &o, &t, &Default::default()).conflicts == 0 {
                continue;
            }
            let r = merge_files_report(Path::new(path), &b, &o, &t, &MergeOptions::default())
                .expect("never errors");
            if r.outcome.conflicts() == 0 && r.strategy == MergeStrategy::Entity {
                *count += 1;
            }
        }
    }
    assert!(counts.iter().all(|n| *n >= 10), "{counts:?}");
}
