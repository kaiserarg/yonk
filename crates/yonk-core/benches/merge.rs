//! Speed budget for the merge driver: parse, match and merge, per MVP
//! language, on small, medium and large files.
//!
//! Run with `cargo bench -p yonk-core`. Bench ids are `<stage>/<lang>/<size>`
//! (`parse3/<lang>_<sequential|many>/<size>` for the three-version parse;
//! `merge_serial/<lang>/<size>` is the whole merge with the three versions
//! parsed one after another, to compare with `merge`, which parses them on
//! helper threads above `PARALLEL_MIN_BYTES`), e.g. `merge/python/large`, so `cargo bench -p yonk-core -- merge/go` runs a
//! subset.
//!
//! The inputs are generated, not checked in, so every language gets the same
//! shape at every size:
//!
//! | size   | functions | lines (about) |
//! |--------|-----------|---------------|
//! | small  | 10        | 100           |
//! | medium | 100       | 1 000         |
//! | large  | 1 000     | 10 000        |
//!
//! Each file is some imports, a class (a struct with methods in Go) and
//! `n` functions. In the merge scenario ours edits the first function, theirs
//! edits the last one and appends a new function, so every merge takes the
//! entity path (an addition is structural) and is clean. The bench checks that
//! once at startup, so it never silently measures the line-merge fallback,
//! and that serial and parallel parses give byte-identical merges.
//!
//! The CI workflow `.github/workflows/perf.yml` runs these benches for the
//! base and the head of a change on the same runner and fails when any bench's
//! median slows by more than the threshold documented in
//! `benches/check_regression.py` (25% by default).

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use std::hint::black_box;
use std::path::Path;
use std::time::Duration;
use yonk_core::matching::{match_entities, Sources};
use yonk_core::merge::{merge_files_report, MergeStrategy};
use yonk_core::parse::{parse_entities, parse_entities_many, with_parse_threads, ParseThreads};
use yonk_core::{Language, MergeOptions};

const SIZES: [(&str, usize); 3] = [("small", 10), ("medium", 100), ("large", 1000)];

#[derive(Clone, Copy)]
struct Lang {
    name: &'static str,
    lang: Language,
    path: &'static str,
}

const LANGS: [Lang; 4] = [
    Lang {
        name: "typescript",
        lang: Language::TypeScript,
        path: "bench.ts",
    },
    Lang {
        name: "javascript",
        lang: Language::JavaScript,
        path: "bench.js",
    },
    Lang {
        name: "python",
        lang: Language::Python,
        path: "bench.py",
    },
    Lang {
        name: "go",
        lang: Language::Go,
        path: "bench.go",
    },
];

/// Which function bodies a generated version edits, and whether it appends
/// an extra function.
#[derive(Clone, Copy, Default)]
struct Edits {
    first: bool,
    last: bool,
    append: bool,
}

/// The three versions of one merge scenario.
struct Scenario {
    base: String,
    ours: String,
    theirs: String,
}

fn scenario(lang: Language, n: usize) -> Scenario {
    Scenario {
        base: source(lang, n, Edits::default()),
        ours: source(
            lang,
            n,
            Edits {
                first: true,
                ..Edits::default()
            },
        ),
        theirs: source(
            lang,
            n,
            Edits {
                last: true,
                append: true,
                ..Edits::default()
            },
        ),
    }
}

/// A body line that differs between edited and unedited versions.
fn tweak(i: usize, n: usize, e: Edits) -> usize {
    let edited = (i == 0 && e.first) || (i + 1 == n && e.last);
    if edited {
        i + 1_000_000
    } else {
        i
    }
}

fn source(lang: Language, n: usize, e: Edits) -> String {
    let count = n + usize::from(e.append);
    let mut s = String::with_capacity(count * 256);
    match lang {
        Language::TypeScript | Language::Tsx | Language::JavaScript => {
            let ts = lang != Language::JavaScript;
            s.push_str("import { readFile } from \"fs\";\nimport * as path from \"path\";\n\n");
            s.push_str("class Store {\n  constructor() {\n    this.items = [];\n  }\n\n");
            s.push_str(
                "  add(item) {\n    this.items.push(item);\n    return this.items.length;\n  }\n\n",
            );
            s.push_str("  size() {\n    return this.items.length;\n  }\n}\n\n");
            for i in 0..count {
                let k = tweak(i, n, e);
                let (arg, ret) = if ts {
                    (": number", ": number")
                } else {
                    ("", "")
                };
                s.push_str(&format!(
                    "export function compute{i}(x{arg}){ret} {{\n  let total = {k};\n  for (let j = 0; j < x; j++) {{\n    total += j * {i};\n    if (total > 1000) {{\n      total -= 7;\n    }}\n  }}\n  return total + path.sep.length;\n}}\n\n"
                ));
            }
        }
        Language::Python => {
            s.push_str("import os\nimport sys\n\n\n");
            s.push_str("class Store:\n    def __init__(self):\n        self.items = []\n\n");
            s.push_str("    def add(self, item):\n        self.items.append(item)\n        return len(self.items)\n\n");
            s.push_str("    def size(self):\n        return len(self.items)\n\n\n");
            for i in 0..count {
                let k = tweak(i, n, e);
                s.push_str(&format!(
                    "def compute{i}(x):\n    total = {k}\n    for j in range(x):\n        total += j * {i}\n        if total > 1000:\n            total -= 7\n    return total + len(os.sep)\n\n\n"
                ));
            }
        }
        // Go.
        _ => {
            s.push_str("package bench\n\nimport (\n\t\"fmt\"\n\t\"os\"\n)\n\n");
            s.push_str("type Store struct {\n\titems []string\n}\n\n");
            s.push_str("func (s *Store) Add(item string) int {\n\ts.items = append(s.items, item)\n\treturn len(s.items)\n}\n\n");
            s.push_str("func (s *Store) Size() int {\n\treturn len(s.items)\n}\n\n");
            for i in 0..count {
                let k = tweak(i, n, e);
                s.push_str(&format!(
                    "func Compute{i}(x int) int {{\n\ttotal := {k}\n\tfor j := 0; j < x; j++ {{\n\t\ttotal += j * {i}\n\t\tif total > 1000 {{\n\t\t\ttotal -= 7\n\t\t}}\n\t}}\n\treturn total + len(os.Args) + len(fmt.Sprint())\n}}\n\n"
                ));
            }
        }
    }
    s
}

/// Fail fast if a scenario would not exercise the entity merge: a bench of
/// the fallback path would hide regressions in the code it is meant to watch.
fn check_scenarios() {
    for l in LANGS {
        for (size, n) in SIZES {
            let sc = scenario(l.lang, n);
            for (which, src) in [
                ("base", &sc.base),
                ("ours", &sc.ours),
                ("theirs", &sc.theirs),
            ] {
                if let Err(err) = parse_entities(l.lang, src) {
                    panic!("{}/{size} {which} does not parse: {err}", l.name);
                }
            }
            let r = merge_files_report(
                Path::new(l.path),
                &sc.base,
                &sc.ours,
                &sc.theirs,
                &MergeOptions::default(),
            )
            .expect("merge_files_report never errors");
            assert_eq!(
                r.strategy,
                MergeStrategy::Entity,
                "{}/{size} did not take the entity path",
                l.name
            );
            assert_eq!(r.outcome.conflicts(), 0, "{}/{size} conflicted", l.name);
            // Parallel and serial parses must give the same merge, byte for
            // byte (bead yonk-slg.69).
            for mode in [ParseThreads::Serial, ParseThreads::Always] {
                let other = with_parse_threads(mode, || {
                    merge_files_report(
                        Path::new(l.path),
                        &sc.base,
                        &sc.ours,
                        &sc.theirs,
                        &MergeOptions::default(),
                    )
                });
                assert_eq!(other.as_ref().ok(), Some(&r), "{}/{size} {mode:?}", l.name);
            }
        }
    }
}

fn benches(c: &mut Criterion) {
    check_scenarios();

    let mut parse = c.benchmark_group("parse");
    for l in LANGS {
        for (size, n) in SIZES {
            let src = source(l.lang, n, Edits::default());
            parse.throughput(Throughput::Bytes(src.len() as u64));
            parse.bench_with_input(BenchmarkId::new(l.name, size), &src, |b, src| {
                b.iter(|| parse_entities(l.lang, black_box(src)))
            });
        }
    }
    parse.finish();

    // The merge's own parse step: base, ours and theirs at once (on helper
    // threads when they are big enough), against parsing them one by one.
    let mut versions = c.benchmark_group("parse3");
    for l in LANGS {
        for (size, n) in SIZES {
            let sc = scenario(l.lang, n);
            let srcs = [sc.base.as_str(), sc.ours.as_str(), sc.theirs.as_str()];
            let bytes: usize = srcs.iter().map(|s| s.len()).sum();
            versions.throughput(Throughput::Bytes(bytes as u64));
            versions.bench_function(
                BenchmarkId::new(format!("{}_sequential", l.name), size),
                |b| b.iter(|| black_box(srcs).map(|s| parse_entities(l.lang, s))),
            );
            versions.bench_function(BenchmarkId::new(format!("{}_many", l.name), size), |b| {
                b.iter(|| parse_entities_many(l.lang, black_box(srcs)))
            });
        }
    }
    versions.finish();

    let mut matching = c.benchmark_group("match");
    for l in LANGS {
        for (size, n) in SIZES {
            let sc = scenario(l.lang, n);
            let parsed = |s: &str| parse_entities(l.lang, s).expect("checked at startup");
            let (b, o, t) = (parsed(&sc.base), parsed(&sc.ours), parsed(&sc.theirs));
            let src = Sources {
                base: &sc.base,
                ours: &sc.ours,
                theirs: &sc.theirs,
            };
            matching.throughput(Throughput::Bytes(sc.base.len() as u64));
            matching.bench_function(BenchmarkId::new(l.name, size), |bench| {
                bench.iter(|| match_entities(black_box(&b), black_box(&o), black_box(&t), src))
            });
        }
    }
    matching.finish();

    let mut merge = c.benchmark_group("merge");
    let opts = MergeOptions::default();
    for l in LANGS {
        for (size, n) in SIZES {
            let sc = scenario(l.lang, n);
            let path = Path::new(l.path);
            merge.throughput(Throughput::Bytes(sc.base.len() as u64));
            merge.bench_function(BenchmarkId::new(l.name, size), |bench| {
                bench.iter(|| {
                    merge_files_report(
                        path,
                        black_box(&sc.base),
                        black_box(&sc.ours),
                        black_box(&sc.theirs),
                        &opts,
                    )
                })
            });
        }
    }
    merge.finish();

    // The same merges with the three versions parsed one after another
    // (bead yonk-slg.69): `merge` must beat this on large files and match it
    // on small ones, which stay on the calling thread.
    let mut serial = c.benchmark_group("merge_serial");
    for l in LANGS {
        for (size, n) in SIZES {
            let sc = scenario(l.lang, n);
            let path = Path::new(l.path);
            serial.throughput(Throughput::Bytes(sc.base.len() as u64));
            serial.bench_function(BenchmarkId::new(l.name, size), |bench| {
                bench.iter(|| {
                    with_parse_threads(ParseThreads::Serial, || {
                        merge_files_report(
                            path,
                            black_box(&sc.base),
                            black_box(&sc.ours),
                            black_box(&sc.theirs),
                            &opts,
                        )
                    })
                })
            });
        }
    }
    serial.finish();
}

fn config() -> Criterion {
    // Short runs keep the CI job to a few minutes; the regression threshold
    // is wide enough to absorb the extra noise.
    Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(2))
        .configure_from_args()
}

criterion_group! {
    name = speed_budget;
    config = config();
    targets = benches
}
criterion_main!(speed_budget);
