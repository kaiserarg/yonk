//! Load sweep for the merge's parallel parse (bead yonk-9njm): how much
//! parsing base, ours and theirs on helper threads (`merge`) gains over
//! parsing them one after another (`merge_serial`) on medium and large
//! files while the machine is busy, to tune
//! [`yonk_core::parse::MAX_LOAD_PER_CORE`].
//!
//! The sweep simulates load with busy threads or separate processes: at
//! load `k`x it runs `k * cores` spinners, so the merge competes with
//! `k` runnable tasks per core, which is what the 1-minute load average
//! counts. Both paths are forced (`ParseThreads::Always` and
//! `ParseThreads::Serial`), so the load average itself plays no part; runs
//! of the two alternate, so drift on a shared machine hits both alike.
//!
//! Run it on a quiet machine (load average near 0), in release mode:
//!
//! ```text
//! YONK_PARSE_CLOCK=0 cargo test --release -p yonk-core --test load_sweep -- --ignored --nocapture
//! ```
//!
//! Disabling the wall clock keeps scheduler delays from cancelling a parse.
//! Also check with the default clock before raising the production cutoff.
//!
//! Knobs (environment): `YONK_SWEEP_LOADS` (default `0,1,2,4,8`, spinners
//! per core, e.g. 16 for an extended sweep), `YONK_SWEEP_REPS` (default 15 timed runs per path and cell),
//! `YONK_SWEEP_SIZES` (default `medium,large`). It prints one Markdown table
//! row per kind, language, size and load: the median wall time of each path and
//! `merge_serial / merge` (above 1.0: threads win).
//!
//! YONK_SWEEP_LOAD_KIND defaults to threads,processes. Set YONK_SWEEP_SPAWN_PREFIX
//! to a whitespace-separated launcher such as systemd-run --user --scope -q.
//!
//! The always-on test only checks that the harness runs and that both
//! paths give the same merge under load; it measures nothing.

use std::hint::black_box;
use std::io::{BufRead, BufReader};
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

#[derive(Clone, Copy)]
enum LoadKind {
    Threads,
    Processes,
}

impl LoadKind {
    fn name(self) -> &'static str {
        match self {
            Self::Threads => "threads",
            Self::Processes => "processes",
        }
    }
}

/// What a spinner process prints once it runs.
const SPINNING: &str = "yonk-sweep-spinning";

#[test]
#[ignore = "subprocess for load_sweep"]
fn spinner_child() {
    if std::env::var("YONK_SWEEP_SPINNER").as_deref() != Ok("1") {
        return;
    }
    println!("{SPINNING}");
    // A closed pipe also stops the load if the parent is killed.
    let reader = std::thread::spawn(|| {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
    });
    let start = Instant::now();
    while !reader.is_finished() && start.elapsed() < Duration::from_secs(600) {
        for _ in 0..1024 {
            std::hint::spin_loop();
        }
    }
}

struct ProcSpinners(Vec<Child>);

impl ProcSpinners {
    fn start(count: usize, prefix: &str) -> std::io::Result<Self> {
        let exe = std::env::current_exe()?;
        let mut group = Self(Vec::new());
        for _ in 0..count {
            let mut words = prefix.split_whitespace();
            let mut cmd = if let Some(program) = words.next() {
                let mut cmd = Command::new(program);
                cmd.args(words).arg(&exe);
                cmd
            } else {
                Command::new(&exe)
            };
            group.0.push(
                cmd.args(["--exact", "spinner_child", "--ignored", "--nocapture"])
                    .env("YONK_SWEEP_SPINNER", "1")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()?,
            );
        }
        // A wrapper can launch successfully but then reject the scope. Its output ends
        // without the spinner's line, however long the machine takes to get there.
        for child in &mut group.0 {
            let mut started = false;
            if let Some(out) = child.stdout.as_mut() {
                for line in BufReader::new(out).lines() {
                    // The test harness may print the test's name on the same line.
                    if line?.contains(SPINNING) {
                        started = true;
                        break;
                    }
                }
            }
            if !started {
                let status = child.wait()?;
                return Err(std::io::Error::other(format!("spinner exited: {status}")));
            }
        }
        Ok(group)
    }

    fn stop(&mut self) {
        for child in &mut self.0 {
            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ProcSpinners {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(unix)]
#[test]
fn failed_prefix_does_not_retry_directly() {
    assert!(ProcSpinners::start(1, "false").is_err());
}

/// `start` splits the prefix at whitespace, so the scripts spell it `${IFS}`.
#[cfg(unix)]
#[test]
fn a_slow_launcher_is_waited_for() {
    assert!(ProcSpinners::start(1, "sh -c sleep${IFS}1;false").is_err());
    let works = r#"sh -c sleep${IFS}1;exec${IFS}"$0"${IFS}"$@""#;
    assert!(ProcSpinners::start(1, works).is_ok());
}

#[test]
fn process_spinners_are_reaped() -> std::io::Result<()> {
    let mut group = ProcSpinners::start(2, "")?;
    // Exercise Drop's cleanup while the handles are still available.
    group.stop();
    for child in &mut group.0 {
        assert!(child.try_wait()?.is_some());
    }
    Ok(())
}

#[cfg(all(target_os = "linux", panic = "unwind"))]
#[test]
fn process_spinners_are_reaped_on_panic() -> std::io::Result<()> {
    let group = ProcSpinners::start(2, "")?;
    let paths: Vec<_> = group
        .0
        .iter()
        .map(|c| format!("/proc/{}", c.id()))
        .collect();
    assert!(paths.iter().all(|p| Path::new(p).exists()));
    let result = std::panic::catch_unwind(move || {
        let _guard = group;
        panic!("simulate a failed merge assertion");
    });
    assert!(result.is_err());
    assert!(paths.iter().all(|p| !Path::new(p).exists()));
    Ok(())
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort_unstable();
    v[v.len() / 2]
}

/// One cell of the table.
struct Cell {
    kind: LoadKind,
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

/// Measure every language and size at every load (spinners per core, e.g. 16 for an extended sweep),
/// `reps` timed runs per path after one warm-up run each. Checks on the
/// way that both paths give the same, clean entity merge.
fn sweep(
    kinds: &[LoadKind],
    loads: &[usize],
    sizes: &[&str],
    reps: usize,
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
    for &kind in kinds {
        for &load in loads {
            eprintln!("{} {load}x", kind.name());
            let (_threads, _processes) = match kind {
                LoadKind::Threads => (Some(Spinners::start(load * cores)), None),
                LoadKind::Processes => (
                    None,
                    Some(
                        ProcSpinners::start(load * cores, prefix).expect("start process spinners"),
                    ),
                ),
            };
            // Let the spinners reach the run queues.
            std::thread::sleep(Duration::from_millis(100));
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
            c.kind.name(),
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
    let loads: Vec<usize> = env_list("YONK_SWEEP_LOADS", "0,1,2,4,8")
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
    let prefix = std::env::var("YONK_SWEEP_SPAWN_PREFIX").unwrap_or_default();
    let label = if prefix.trim().is_empty() {
        "none"
    } else {
        &prefix
    };
    let loadavg = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    println!(
        "cores: {cores}, MAX_LOAD_PER_CORE: {MAX_LOAD_PER_CORE}, loadavg before: {}, reps: {reps}, prefix: {label}",
        loadavg.trim()
    );
    let kinds: Vec<_> = env_list("YONK_SWEEP_LOAD_KIND", "threads,processes")
        .iter()
        .map(|s| match s.as_str() {
            "threads" => LoadKind::Threads,
            "processes" => LoadKind::Processes,
            _ => panic!("unknown load kind {s}, expected threads or processes"),
        })
        .collect();
    let cells = sweep(&kinds, &loads, &sizes, reps, &prefix);
    println!("{}", table(&cells));
}

/// The harness runs, and the threaded and serial merges agree while the
/// machine is loaded. Measures nothing (timings on CI are meaningless).
#[test]
fn load_sweep_harness_runs() {
    let cells = sweep(
        &[LoadKind::Threads, LoadKind::Processes],
        &[0, 1],
        &["small"],
        1,
        "",
    );
    assert_eq!(cells.len(), LANGS.len() * 2 * 2);
    let t = table(&cells);
    assert_eq!(t.lines().count(), 2 + cells.len());
    assert!(t.contains("| processes |"));
    assert!(t.contains("| python | small | 1 |"), "{t}");
}
