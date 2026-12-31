//! `yonk stats` totals are the sum of the records in the stats file and
//! nothing else: whatever the order of its lines, however many files it was
//! joined from, and whatever blank, garbage or torn lines sit between them.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::merge::{EntityCounts, FallbackReason, MergeStrategy};
use yonk_core::stats::{
    aggregate, aggregate_since, append, append_view, badge_markdown, top_languages, Bucket, Record,
    Totals, ViewRecord,
};
use yonk_core::Language;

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

/// A scratch directory, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("yonk-prop-stats-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}

impl Deref for Dir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, usize>>);

impl Counts {
    fn hit_if(&self, happened: bool, name: &'static str) {
        *self.0.borrow_mut().entry(name).or_default() += usize::from(happened);
    }

    fn at_least(&self, floor: usize, names: &[&str]) {
        let counts = self.0.borrow();
        for name in names {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>) {
    TestRunner::new(config())
        .run(&strategy, test)
        .unwrap_or_else(|e| panic!("{e}"));
}

#[derive(Debug, Clone)]
enum Rec {
    Merge(Record),
    View(ViewRecord),
}

impl Rec {
    fn ts(&self) -> u64 {
        match self {
            Rec::Merge(r) => r.ts,
            Rec::View(v) => v.ts,
        }
    }

    fn json(&self) -> String {
        match self {
            Rec::Merge(r) => serde_json::to_string(r),
            Rec::View(v) => serde_json::to_string(v),
        }
        .unwrap()
    }
}

fn count(extreme: bool) -> BoxedStrategy<usize> {
    if extreme {
        let huge = vec![
            usize::MAX,
            usize::MAX - 1,
            usize::MAX / 2,
            usize::MAX / 2 + 1,
        ];
        prop_oneof![3 => 0usize..6, 1 => select(huge)].boxed()
    } else {
        (0usize..6).boxed()
    }
}

fn ts() -> impl Strategy<Value = u64> {
    prop_oneof![12 => 0u64..20, 1 => Just(u64::MAX)]
}

fn merge_record(extreme: bool) -> impl Strategy<Value = Rec> {
    let languages = vec![
        None,
        Some(Language::TypeScript),
        Some(Language::Tsx),
        Some(Language::JavaScript),
        Some(Language::Python),
        Some(Language::Go),
    ];
    let strategies = vec![
        MergeStrategy::Trivial,
        MergeStrategy::Entity,
        MergeStrategy::GitIdentical,
        MergeStrategy::Line(FallbackReason::UnsupportedLanguage),
        MergeStrategy::Line(FallbackReason::ParseError),
        MergeStrategy::Line(FallbackReason::EntityConflict),
    ];
    let n = || count(extreme);
    let entities = (n(), n(), n(), n(), n()).prop_map(|(total, ours, theirs, both, conflicted)| {
        EntityCounts {
            total,
            ours,
            theirs,
            both,
            conflicted,
        }
    });
    let rare = || prop::bool::weighted(0.1);
    (
        (ts(), select(languages), select(strategies)),
        // Half the merges end clean, as most real ones do.
        (prop_oneof![Just(0usize), n()], n()),
        prop::option::of(entities),
        (prop_oneof![Just(0usize), n()], any::<bool>()),
        (rare(), rare(), rare()),
    )
        .prop_map(
            |((ts, lang, strategy), (left, line), entities, (breaks, refused), odd)| {
                let mut r = Record::new(ts, lang, strategy, left, line)
                    .with_entities(entities)
                    .with_breaks(breaks)
                    .with_refused_clean(refused)
                    .with_git_text_taken(!refused);
                let (no_language, no_strategy, conflict) = odd;
                if no_language {
                    r.language.clear();
                }
                if no_strategy {
                    r.strategy.clear();
                }
                if conflict {
                    r.outcome = "conflict".into();
                }
                Rec::Merge(r)
            },
        )
}

fn view_record(extreme: bool) -> impl Strategy<Value = Rec> {
    let bytes = move || {
        if extreme {
            count(true).prop_map(|n| n as u64).boxed()
        } else {
            (0u64..200).boxed()
        }
    };
    let views = vec!["diff", "diff:entity", "outline", "show \"x\"", ""];
    (ts(), select(views), bytes(), bytes())
        .prop_map(|(ts, view, bytes, git)| Rec::View(ViewRecord::new(ts, view, bytes, git)))
}

fn record(extreme: bool) -> impl Strategy<Value = Rec> {
    prop_oneof![2 => merge_record(extreme), 1 => view_record(extreme)]
}

/// Extreme counts stay in their own files: a saturated total hides errors.
fn records() -> impl Strategy<Value = Vec<Rec>> {
    prop_oneof![
        4 => prop::collection::vec(record(false), 0..=30),
        1 => prop::collection::vec(record(true), 0..=30),
    ]
}

/// Lines that are JSON, or close to it, but not one record.
const NEAR_MISSES: [&str; 12] = [
    "{}",
    "null",
    "[]",
    "[1,\"clean\"]",
    "[1,\"diff\",3,4]",
    " [1,\"clean\"]",
    "{\"outcome\":1}",
    "{\"outcome\":\"clean\",\"conflicts\":-1}",
    "{\"outcome\":\"clean\",\"conflicts\":18446744073709551616}",
    "{\"ts\":1,\"view\":\"diff\",\"bytes\":3}",
    "{\"outcome\":\"clean\"}{\"outcome\":\"clean\"}",
    "{\"outcome\":\"clean\"",
];

/// A line that holds no record: blank (ignored) or bad (counted as skipped).
fn junk() -> impl Strategy<Value = String> {
    let garbage = "[^\n]{1,20}".prop_filter("blank or an object", |s| {
        !s.trim().is_empty() && !s.trim_start().starts_with('{')
    });
    prop_oneof![
        select(vec!["", " ", "\t", "\r"]).prop_map(String::from),
        garbage,
        select(&NEAR_MISSES[..]).prop_map(String::from),
    ]
}

/// A generated stats file, with what the generator knows about it.
#[derive(Debug, Clone)]
struct File {
    recs: Vec<Rec>,
    text: String,
    blank: usize,
    bad: u64,
    arrays: usize,
    torn: bool,
}

fn file() -> impl Strategy<Value = File> {
    (
        records(),
        prop::collection::vec((any::<Index>(), junk()), 0..6),
        prop::option::of((record(false), any::<Index>())),
    )
        .prop_map(|(recs, junk, torn)| {
            let mut lines = written(&recs);
            let (mut blank, mut bad, mut arrays) = (0, 0, 0);
            for (at, line) in junk {
                if line.trim().is_empty() {
                    blank += 1;
                } else {
                    bad += 1;
                    arrays += usize::from(line.trim_start().starts_with("[1,"));
                }
                lines.insert(at.index(lines.len() + 1), line);
            }
            let mut text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            if let Some((rec, at)) = &torn {
                // A proper prefix of an object is never one. All ASCII.
                let json = rec.json();
                text.push_str(&json[..1 + at.index(json.len() - 1)]);
                bad += 1;
            }
            File {
                recs,
                text,
                blank,
                bad,
                arrays,
                torn: torn.is_some(),
            }
        })
}

/// The lines `append` and `append_view` write for these records.
fn written(recs: &[Rec]) -> Vec<String> {
    let dir = Dir::new();
    let path = dir.join("yonk/stats.jsonl");
    for rec in recs {
        match rec {
            Rec::Merge(r) => append(&path, r),
            Rec::View(v) => append_view(&path, v),
        }
        .unwrap();
    }
    if recs.is_empty() {
        return Vec::new();
    }
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.ends_with('\n'));
    let lines: Vec<String> = text.lines().map(String::from).collect();
    assert_eq!(lines.len(), recs.len(), "one line per record");
    lines
}

/// The totals, worked out here from the records alone: summed without
/// overflow, then capped. The flag says whether any sum was capped.
fn expected<'a>(recs: impl IntoIterator<Item = &'a Rec>, bad: u64) -> (Totals, bool) {
    let (mut merges, mut views) = (Vec::new(), Vec::new());
    for rec in recs {
        match rec {
            Rec::Merge(r) => merges.push(r),
            Rec::View(v) => views.push(v),
        }
    }
    let capped = Cell::new(false);
    let cap = |n: u128| {
        u64::try_from(n).unwrap_or_else(|_| {
            capped.set(true);
            u64::MAX
        })
    };
    let number = |keep: &dyn Fn(&Record) -> bool| merges.iter().filter(|r| keep(r)).count() as u64;
    let sum = |of: &dyn Fn(&Record) -> usize| cap(merges.iter().map(|r| of(r) as u128).sum());
    let entities =
        |of: &dyn Fn(&EntityCounts) -> usize| sum(&|r| r.entities.as_ref().map_or(0, of));
    let removed = |r: &Record| r.line_conflicts - r.line_conflicts.min(r.conflicts);
    let clean = |r: &Record| r.conflicts == 0 && r.outcome != "conflict";
    let buckets = |key: &dyn Fn(&Record) -> String| {
        let mut sums: BTreeMap<String, (u64, u128)> = BTreeMap::new();
        for r in &merges {
            let key = Some(key(r)).filter(|k| !k.is_empty());
            let sum = sums.entry(key.unwrap_or("unknown".into())).or_default();
            sum.0 += 1;
            sum.1 += removed(r) as u128;
        }
        sums.into_iter()
            .map(|(key, (merges, avoided))| {
                let conflicts_avoided = cap(avoided);
                (
                    key,
                    Bucket {
                        merges,
                        conflicts_avoided,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    let totals = Totals {
        merges: merges.len() as u64,
        clean: number(&clean),
        conflicted: number(&|r| !clean(r)),
        merges_saved: number(&|r| clean(r) && r.line_conflicts > 0),
        conflicts_avoided: sum(&removed),
        conflicts_left: sum(&|r| r.conflicts),
        skipped_lines: bad,
        entity_merges: number(&|r| r.entities.is_some()),
        entities: entities(&|e| e.total),
        entities_changed_both: entities(&|e| e.both),
        entities_conflicted: entities(&|e| e.conflicted),
        breaks_caught: sum(&|r| r.breaks),
        clean_merges_refused: number(&|r| r.refused_clean && r.breaks == 0),
        git_text_taken: number(&|r| clean(r) && r.git_text_taken),
        views: views.len() as u64,
        view_bytes: cap(views.iter().map(|v| v.bytes as u128).sum()),
        view_git_bytes: cap(views.iter().map(|v| v.git_bytes as u128).sum()),
        by_language: buckets(&|r| r.language.clone()),
        by_strategy: buckets(&|r| r.strategy.clone()),
    };
    (totals, capped.get())
}

/// Each grouping accounts for every merge and every avoided conflict.
fn check_buckets(t: &Totals) -> Result<(), TestCaseError> {
    for buckets in [&t.by_language, &t.by_strategy] {
        let merges: u64 = buckets.values().map(|b| b.merges).sum();
        let avoided = buckets
            .values()
            .fold(0u64, |n, b| n.saturating_add(b.conflicts_avoided));
        prop_assert_eq!(merges, t.merges);
        prop_assert_eq!(avoided, t.conflicts_avoided);
    }
    Ok(())
}

fn check_tokens(t: &Totals) -> Result<(), TestCaseError> {
    let net = i128::from(t.view_git_bytes) - i128::from(t.view_bytes);
    prop_assert_eq!(i128::from(t.tokens_saved()), net.max(0) / 4);
    Ok(())
}

#[test]
fn totals_match_the_records() {
    let seen = Counts::default();
    check(file(), |f| {
        let got = aggregate(&f.text);
        let (want, capped) = expected(&f.recs, f.bad);
        prop_assert_eq!(&got, &want);
        check_buckets(&got)?;
        check_tokens(&got)?;

        seen.hit_if(f.recs.is_empty(), "no records");
        seen.hit_if(f.torn, "torn line");
        seen.hit_if(f.blank > 0, "blank line");
        seen.hit_if(f.bad > u64::from(f.torn), "garbage line");
        seen.hit_if(f.arrays > 0, "array line");
        seen.hit_if(want.views > 0, "view");
        seen.hit_if(want.merges_saved > 0, "saved merge");
        seen.hit_if(want.clean_merges_refused > 0, "refused clean merge");
        seen.hit_if(want.git_text_taken > 0, "git's text taken");
        seen.hit_if(capped, "saturated sum");
        seen.hit_if(want.by_language.contains_key("unknown"), "unknown bucket");
        let longer = |r: &Rec| matches!(r, Rec::View(v) if v.bytes > v.git_bytes);
        seen.hit_if(f.recs.iter().any(longer), "view longer than git");
        seen.hit_if(want.view_bytes > want.view_git_bytes, "net loss");
        seen.hit_if(got.tokens_saved() > 0, "tokens saved");
        Ok(())
    });
    seen.at_least(3, &["no records"]);
    seen.at_least(
        20,
        &[
            "torn line",
            "blank line",
            "garbage line",
            "array line",
            "view",
            "saved merge",
            "refused clean merge",
            "git's text taken",
            "saturated sum",
            "unknown bucket",
            "view longer than git",
            "net loss",
            "tokens saved",
        ],
    );
}

/// The totals of two files, added field by field.
fn plus(a: &Totals, b: &Totals) -> Totals {
    let buckets = |a: &BTreeMap<String, Bucket>, b: &BTreeMap<String, Bucket>| {
        let mut all = a.clone();
        for (key, more) in b {
            let sum = all.entry(key.clone()).or_default();
            sum.merges += more.merges;
            sum.conflicts_avoided = sum.conflicts_avoided.saturating_add(more.conflicts_avoided);
        }
        all
    };
    Totals {
        merges: a.merges + b.merges,
        clean: a.clean + b.clean,
        conflicted: a.conflicted + b.conflicted,
        merges_saved: a.merges_saved + b.merges_saved,
        conflicts_avoided: a.conflicts_avoided.saturating_add(b.conflicts_avoided),
        conflicts_left: a.conflicts_left.saturating_add(b.conflicts_left),
        skipped_lines: a.skipped_lines + b.skipped_lines,
        entity_merges: a.entity_merges + b.entity_merges,
        entities: a.entities.saturating_add(b.entities),
        entities_changed_both: a
            .entities_changed_both
            .saturating_add(b.entities_changed_both),
        entities_conflicted: a.entities_conflicted.saturating_add(b.entities_conflicted),
        breaks_caught: a.breaks_caught.saturating_add(b.breaks_caught),
        clean_merges_refused: a.clean_merges_refused + b.clean_merges_refused,
        git_text_taken: a.git_text_taken + b.git_text_taken,
        views: a.views + b.views,
        view_bytes: a.view_bytes.saturating_add(b.view_bytes),
        view_git_bytes: a.view_git_bytes.saturating_add(b.view_git_bytes),
        by_language: buckets(&a.by_language, &b.by_language),
        by_strategy: buckets(&a.by_strategy, &b.by_strategy),
    }
}

#[test]
fn order_and_joining_do_not_matter() {
    let seen = Counts::default();
    // At most 30 records, 5 junk lines and a torn one per file.
    let keys = prop::collection::vec(any::<u32>(), 36);
    check((file(), file(), keys), |(a, b, keys)| {
        let first = aggregate(&a.text);
        let lines: Vec<&str> = a.text.lines().collect();
        prop_assert!(lines.len() <= keys.len());
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by_key(|&i| keys[i]);
        let shuffled: Vec<&str> = order.iter().map(|&i| lines[i]).collect();
        prop_assert_eq!(&aggregate(&shuffled.join("\n")), &first);

        let newline = if a.torn { "\n" } else { "" };
        let joined = aggregate(&format!("{}{newline}{}", a.text, b.text));
        prop_assert_eq!(joined, plus(&first, &aggregate(&b.text)));

        seen.hit_if(shuffled != lines, "order changed");
        seen.hit_if(
            a.torn && order.last() != Some(&(lines.len() - 1)),
            "torn line moved",
        );
        seen.hit_if(a.torn && !b.recs.is_empty(), "joined after a torn line");
        seen.hit_if(!a.recs.is_empty() && !b.recs.is_empty(), "two real files");
        Ok(())
    });
    seen.at_least(
        20,
        &[
            "order changed",
            "torn line moved",
            "joined after a torn line",
            "two real files",
        ],
    );
}

#[derive(Debug, Clone)]
enum Cutoff {
    At(Index),
    JustAfter(Index),
    Zero,
    Any(u64),
}

#[test]
fn since_keeps_the_documented_window() {
    let seen = Counts::default();
    let cutoff = prop_oneof![
        3 => any::<Index>().prop_map(Cutoff::At),
        1 => any::<Index>().prop_map(Cutoff::JustAfter),
        2 => Just(Cutoff::Zero),
        1 => (0u64..22).prop_map(Cutoff::Any),
    ];
    check((file(), cutoff), |(f, cutoff)| {
        let ts_of = |i: Index| match f.recs.len() {
            0 => 0,
            n => f.recs[i.index(n)].ts(),
        };
        let since = match cutoff {
            Cutoff::At(i) => ts_of(i),
            Cutoff::JustAfter(i) => ts_of(i).saturating_add(1),
            Cutoff::Zero => 0,
            Cutoff::Any(n) => n,
        };
        let kept = |r: &&Rec| r.ts() >= since && r.ts() != 0;
        // A bad line has no timestamp to judge it by: it always counts.
        let (want, _) = expected(f.recs.iter().filter(kept), f.bad);
        let got = aggregate_since(&f.text, Some(since));
        prop_assert_eq!(&got, &want);
        check_buckets(&got)?;
        check_tokens(&got)?;
        prop_assert_eq!(aggregate_since(&f.text, None), aggregate(&f.text));

        let any = |test: &dyn Fn(u64) -> bool| f.recs.iter().any(|r| test(r.ts()));
        seen.hit_if(any(&|ts| ts == since && ts != 0), "exactly at the cutoff");
        seen.hit_if(any(&|ts| ts != 0 && ts < since), "before the cutoff");
        seen.hit_if(since == 0 && any(&|ts| ts == 0), "no timestamp, cutoff 0");
        Ok(())
    });
    seen.at_least(
        20,
        &[
            "exactly at the cutoff",
            "before the cutoff",
            "no timestamp, cutoff 0",
        ],
    );
}

#[derive(Debug, Clone)]
enum Damage {
    Truncate(Index),
    Splice(Index, String),
}

#[test]
fn garbage_never_panics() {
    let seen = Counts::default();
    let damage = prop_oneof![
        any::<Index>().prop_map(Damage::Truncate),
        (
            any::<Index>(),
            "[\\[\\]{}\",:0-9e\n\r\\\\\u{0}\u{2028}é-]{1,8}"
        )
            .prop_map(|(at, s)| Damage::Splice(at, s)),
        (any::<Index>(), "(?s).{1,8}").prop_map(|(at, s)| Damage::Splice(at, s)),
    ];
    let damages = prop::collection::vec(damage, 1..4);
    check((file(), damages, ts()), |(f, damages, since)| {
        let mut text = f.text.clone();
        for damage in &damages {
            let ends: Vec<usize> = (0..=text.len())
                .filter(|&i| text.is_char_boundary(i))
                .collect();
            match damage {
                Damage::Truncate(at) => text.truncate(*at.get(&ends)),
                Damage::Splice(at, s) => text.insert_str(*at.get(&ends), s),
            }
        }
        let t = aggregate(&text);
        let lines = text.lines().filter(|l| !l.trim().is_empty()).count() as u64;
        prop_assert_eq!(t.merges + t.views + t.skipped_lines, lines);
        prop_assert_eq!(t.clean + t.conflicted, t.merges);
        check_buckets(&t)?;
        check_tokens(&t)?;
        prop_assert!(badge_markdown(&t).contains(&t.conflicts_avoided.to_string()));
        prop_assert!(top_languages(&t, 3).len() <= 3);

        let recent = aggregate_since(&text, Some(since));
        prop_assert_eq!(recent.skipped_lines, t.skipped_lines);
        prop_assert!(recent.merges <= t.merges && recent.views <= t.views);
        check_buckets(&recent)?;

        seen.hit_if(t.skipped_lines > f.bad, "a record was damaged");
        seen.hit_if(t.merges + t.views > 0, "a record survived");
        Ok(())
    });
    seen.at_least(20, &["a record was damaged", "a record survived"]);
}
