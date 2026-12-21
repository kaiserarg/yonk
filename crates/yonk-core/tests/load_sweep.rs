//! Load sweep for the merge's parallel parse (bead yonk-9njm): how much
//! parsing base, ours and theirs on helper threads (`merge`) gains over
//! parsing them one after another (`merge_serial`) on medium and large
//! files while the machine is busy, to tune
//! [`yonk_core::parse::MAX_LOAD_PER_CORE`].
//!
//! The sweep simulates load with busy threads or child processes: at
//! load `k`x it runs `k * cores` spinners, so the merge competes with
//! `k` runnable tasks per core, which is what the 1-minute load average
//! counts. Both paths are forced (`ParseThreads::Always` and
//! `ParseThreads::Serial`), so the load average itself plays no part; runs
//! of the two alternate, so drift on a shared machine hits both alike.
//!
//! Run it on a quiet machine (load average near 0), in release mode:
//!
//! ```text
//! cargo test --release -p yonk-core --test load_sweep -- --ignored --nocapture
//! ```
//!
//! Knobs (environment): `YONK_SWEEP_LOADS` (default `0,1,2,4`, spinners
//! per core), `YONK_SWEEP_REPS` (default 15 timed runs per path and cell),
//! `YONK_SWEEP_SIZES` (default `medium,large`). It prints one Markdown table
//! row per language, size and load: the median wall time of each path and
//! `merge_serial / merge` (above 1.0: threads win).
//!
//! Set YONK_SWEEP_LOAD_KIND to threads (default) or processes. For processes,
//! YONK_SWEEP_SPAWN_PREFIX accepts a whitespace-separated command that execs
//! the spinner in place, e.g. systemd-run --user --scope -q.
//!
//! The always-on test only checks that the harness runs and that both
//! paths give the same merge under load; it measures nothing.

use std::hint::black_box;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yonk_core::merge::{merge_files_report, MergeStrategy};
use yonk_core::parse::{with_parse_threads, ParseThreads, MAX_LOAD_PER_CORE};
use yonk_core::{Language, MergeOptions};

/// Functions per generated file, as in `benches/merge.rs`.
const SIZES: [(&str, usize); 3] = [("small", 10), ("medium", 100), ("large", 1000)];

const LANGS: [(&str, Language, &str); 3] = [
    ("typescript", Language::TypeScript, "sweep.ts"),
    ("python", Language::Python, "sweep.py"),
    ("go", Language::Go, "sweep.go"),
];

/// One generated file of `n` functions; `edit_first` / `edit_last` change
/// that function's body, `append` adds one more function (the same shape as
/// the speed-budget bench, so the merge takes the entity path).
fn source(lang: Language, n: usize, edit_first: bool, edit_last: bool, append: bool) -> String {
    use std::fmt::Write as _;
    let count = n + usize::from(append);
    let mut s = String::with_capacity(count * 256);
    let k = |i: usize| {
        if (i == 0 && edit_first) || (i + 1 == n && edit_last) {
            i + 1_000_000
        } else {
            i
        }
    };
    match lang {
        Language::Python => {
            s.push_str("import os\n\n\n");
            for i in 0..count {
                let _ = write!(
                    s,
                    "def compute{i}(x):\n    total = {}\n    for j in range(x):\n        total += j * {i}\n        if total > 1000:\n            total -= 7\n    return total + len(os.sep)\n\n\n",
                    k(i)
                );
            }
        }
        Language::Go => {
            s.push_str("package sweep\n\nimport \"os\"\n\n");
            for i in 0..count {
                let _ = write!(
                    s,
                    "func Compute{i}(x int) int {{\n\ttotal := {}\n\tfor j := 0; j < x; j++ {{\n\t\ttotal += j * {i}\n\t\tif total > 1000 {{\n\t\t\ttotal -= 7\n\t\t}}\n\t}}\n\treturn total + len(os.Args)\n}}\n\n",
                    k(i)
                );
            }
        }
        _ => {
            s.push_str("import * as path from \"path\";\n\n");
            for i in 0..count {
                let _ = write!(
                    s,
                    "export function compute{i}(x: number): number {{\n  let total = {};\n  for (let j = 0; j < x; j++) {{\n    total += j * {i};\n    if (total > 1000) {{\n      total -= 7;\n    }}\n  }}\n  return total + path.sep.length;\n}}\n\n",
                    k(i)
                );
            }
        }
    }
    s
}

struct Scenario {
    path: &'static str,
    base: String,
    ours: String,
    theirs: String,
}

fn scenario(lang: Language, path: &'static str, n: usize) -> Scenario {
    Scenario {
        path,
        base: source(lang, n, false, false, false),
        ours: source(lang, n, true, false, false),
        theirs: source(lang, n, false, true, true),
    }
}

/// One whole merge with the three versions parsed in `mode`.
fn run(sc: &Scenario, mode: ParseThreads) -> yonk_core::merge::MergeReport {
    with_parse_threads(mode, || {
        merge_files_report(
            Path::new(sc.path),
            black_box(&sc.base),
            black_box(&sc.ours),
            black_box(&sc.theirs),
            &MergeOptions::default(),
        )
    })
    .expect("merge_files_report never errors")
}

/// `per_core * cores` threads spinning until dropped: simulated load.
struct Spinners {
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl Spinners {
    fn start(count: usize) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let handles = (0..count)
            .map(|_| {
                let stop = Arc::clone(&stop);
                std::thread::spawn(move || {
                    let mut x = 0u64;
                    while !stop.load(Ordering::Relaxed) {
                        for _ in 0..1024 {
                            x = black_box(
                                x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1),
                            );
                        }
                    }
                })
            })
            .collect();
        Spinners { stop, handles }
    }
}

impl Drop for Spinners {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

#[test]
#[ignore = "child process for load_sweep"]
fn sweep_spinner() {
    if std::env::var("YONK_SWEEP_SPIN").as_deref() == Ok("1") {
        let mut x = 0u64;
        loop {
            x = black_box(x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1));
        }
    }
}

struct SpinProcs(Vec<Child>);

impl SpinProcs {
    fn start(count: usize, prefix: &str) -> Self {
        let exe = std::env::current_exe().unwrap();
        let mut words = prefix.split_whitespace();
        let mut cmd = if let Some(program) = words.next() {
            let mut cmd = Command::new(program);
            cmd.args(words).arg(exe);
            cmd
        } else {
            Command::new(exe)
        };
        cmd.args(["--ignored", "--exact", "sweep_spinner", "--nocapture"])
            .env("YONK_SWEEP_SPIN", "1")
            .stdout(Stdio::null());
        let mut guard = Self(Vec::new());
        for _ in 0..count {
            guard
                .0
                .push(cmd.spawn().unwrap_or_else(|e| {
                    panic!("spinner spawn with prefix {prefix:?} failed: {e}")
                }));
        }
        guard
    }

    fn check(&mut self, prefix: &str) {
        for child in &mut self.0 {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("spinner with prefix {prefix:?} exited early: {status}");
            }
        }
    }
}

impl Drop for SpinProcs {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
        if !std::thread::panicking() {
            assert!(self
                .0
                .iter_mut()
                .all(|child| child.try_wait().unwrap().is_some()));
        }
    }
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort_unstable();
    v[v.len() / 2]
}

/// One cell of the table.
struct Cell {
    kind: &'static str,
    lang: &'static str,
    size: &'static str,
    load: usize,
    serial: Duration,
    threaded: Duration,
}

impl Cell {
    fn ratio(&self) -> f64 {
        self.serial.as_secs_f64() / self.threaded.as_secs_f64().max(1e-9)
    }
}

/// Measure every language and size at every load (spinners per core),
/// `reps` timed runs per path after one warm-up run each. Checks on the
/// way that both paths give the same, clean entity merge.
fn sweep(
    loads: &[usize],
    sizes: &[&str],
    reps: usize,
    kind: &'static str,
    prefix: &str,
) -> Vec<Cell> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut cells = Vec::new();
    let scenarios: Vec<_> = LANGS
        .iter()
        .flat_map(|&(lang_name, lang, path)| {
            SIZES
                .iter()
                .filter(|(size, _)| sizes.contains(size))
                .map(move |&(size, n)| (lang_name, size, scenario(lang, path, n)))
        })
        .collect();
    for &load in loads {
        let (_threads, mut processes) = match kind {
            "threads" => (Some(Spinners::start(load * cores)), None),
            "processes" => (None, Some(SpinProcs::start(load * cores, prefix))),
            _ => panic!("YONK_SWEEP_LOAD_KIND must be threads or processes"),
        };
        // Let the spinners reach the run queues.
        std::thread::sleep(Duration::from_millis(100));
        if let Some(guard) = &mut processes {
            guard.check(prefix);
        }
        for (lang, size, sc) in &scenarios {
            let serial = run(sc, ParseThreads::Serial);
            let threaded = run(sc, ParseThreads::Always);
            assert_eq!(serial, threaded, "{lang}/{size} at load {load}x");
            assert_eq!(serial.strategy, MergeStrategy::Entity, "{lang}/{size}");
            assert_eq!(serial.outcome.conflicts(), 0, "{lang}/{size}");
            let (mut s, mut t) = (Vec::with_capacity(reps), Vec::with_capacity(reps));
            for _ in 0..reps {
                let start = Instant::now();
                black_box(run(sc, ParseThreads::Serial));
                s.push(start.elapsed());
                let start = Instant::now();
                black_box(run(sc, ParseThreads::Always));
                t.push(start.elapsed());
            }
            cells.push(Cell {
                kind,
                lang,
                size,
                load,
                serial: median(s),
                threaded: median(t),
            });
        }
        if let Some(guard) = &mut processes {
            guard.check(prefix);
        }
    }
    cells
}

fn table(cells: &[Cell]) -> String {
    let mut out = String::from(
        "| kind | lang | size | load (x cores) | merge_serial | merge (threads) | serial / threads |\n|---|---|---|---|---|---|---|\n",
    );
    for c in cells {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {:.2} ms | {:.2} ms | {:.2} |\n",
            c.kind,
            c.lang,
            c.size,
            c.load,
            c.serial.as_secs_f64() * 1e3,
            c.threaded.as_secs_f64() * 1e3,
            c.ratio()
        ));
    }
    out
}

fn env_list(name: &str, default: &str) -> Vec<String> {
    std::env::var(name)
        .unwrap_or_else(|_| default.to_string())
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[test]
#[ignore = "measurement, not a check: run on a quiet machine with --release -- --ignored --nocapture"]
fn load_sweep() {
    let loads: Vec<usize> = env_list("YONK_SWEEP_LOADS", "0,1,2,4")
        .iter()
        .map(|s| s.parse().expect("YONK_SWEEP_LOADS: whole numbers"))
        .collect();
    let sizes = env_list("YONK_SWEEP_SIZES", "medium,large");
    let sizes: Vec<&str> = sizes.iter().map(String::as_str).collect();
    let reps = std::env::var("YONK_SWEEP_REPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(15);
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let kind = match std::env::var("YONK_SWEEP_LOAD_KIND").as_deref() {
        Ok("threads") | Err(std::env::VarError::NotPresent) => "threads",
        Ok("processes") => "processes",
        _ => panic!("YONK_SWEEP_LOAD_KIND must be threads or processes"),
    };
    let prefix = std::env::var("YONK_SWEEP_SPAWN_PREFIX").unwrap_or_default();
    let loadavg = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    println!(
        "cores: {cores}, MAX_LOAD_PER_CORE: {MAX_LOAD_PER_CORE}, loadavg before: {}, reps: {reps}, kind: {kind}, prefix: {prefix:?}",
        loadavg.trim()
    );
    let cells = sweep(&loads, &sizes, reps, kind, &prefix);
    println!("{}", table(&cells));
}

/// The harness runs, and the threaded and serial merges agree while the
/// machine is loaded. Measures nothing (timings on CI are meaningless).
#[test]
fn load_sweep_harness_runs() {
    let cells = sweep(&[0, 1], &["small"], 1, "threads", "");
    assert_eq!(cells.len(), LANGS.len() * 2);
    let t = table(&cells);
    assert_eq!(t.lines().count(), 2 + cells.len());
    assert!(t.contains("| python | small | 1 |"), "{t}");
}

#[test]
fn load_sweep_processes_run_and_are_reaped() {
    // SpinProcs::drop checks try_wait after reaping every child.
    let cells = sweep(&[1], &["small"], 1, "processes", "");
    assert_eq!(cells.len(), LANGS.len());
    assert!(table(&cells).contains("| processes | python | small | 1 |"));
}
