//! `yonk dupes`: drift radar. Find functions that duplicate each other across
//! this worktree and other agents' worktrees and branches. The scan is
//! `yonk_core::dupes::scan::build_index`; matching is `yonk_core::dupes`.
//!
//! Modes:
//!
//! * `yonk dupes [paths...]`: groups of near-duplicate functions. By
//!   default a group needs a member outside this worktree (another
//!   worktree's or branch's new or changed function); `--all` also reports
//!   duplicates entirely within this worktree. `paths` keeps only groups
//!   with a member in those files or directories. Each group says whether
//!   it is `cross_source` (members from more than one worktree or branch).
//!   The same `path::name` on two sources is one function being edited
//!   twice (that is `yonk radar`'s job), never a duplicate.
//! * `--similar-to <path>::<name>`: functions similar to that function of
//!   this worktree (any size, `--min-tokens` applies to the candidates).
//! * `--code <file|->` (with `--lang <name|ext|path>` for stdin): functions
//!   similar to each function of the given source.
//!
//! Test fixtures and vendored code (`fixtures/`, `__fixtures__/`,
//! `testdata/`, `vendor/`, `third_party/`, `node_modules/`, `*.min.js`)
//! are skipped in every source, plus the patterns of `.yonkignore` at the
//! top of the worktree and of each `--exclude` (gitignore-style, later
//! rules win, `!pattern` includes again). `--no-default-excludes` drops the
//! built-in list. See `yonk_core::dupes::exclude`.
//!
//! Exit codes: 0 (also when duplicates are found), 2 with `--check` when a
//! reported group has a member in this worktree that this branch added or
//! changed since its merge base with `origin/main` (else `main`, else
//! `master`; with none of them, any member here; `--base <ref>` names the
//! main line instead) *and* a member in another worktree or branch (with
//! `--similar-to`/`--code`: when anything matches), 1 on error (not a
//! repository, bad arguments, git missing, an unknown `--base` ref).
//!
//! `--json` (schema `version` 1):
//! `{version, threshold, min_tokens, checked: {worktrees, branches, files,
//! functions, excluded}, groups: [{cross_source, members: [Loc + similarity]}],
//! warnings}`; members carry `origin`, `branch`, `worktree`, `path`,
//! `name`, `kind`, `start_line`, `end_line` and `similarity` to the group's
//! first member. `--similar-to` prints `target` and `matches` instead of
//! `groups`; `--code` prints `functions: [{name, kind, start_line,
//! end_line, matches}]`. With `--check`, each group also carries
//! `fails_check` and each member here `added_here`: whether it counts as
//! added or changed since the merge base (bead yonk-ey0a).
//!
//! For other commands (the MCP server): [`report_json`] runs the group
//! report as `--json` would print it, and [`similar_to_code`] the `--code`
//! report as a JSON value.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{anyhow, bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::dupes::exclude::Exclude;
use yonk_core::dupes::scan::{build_index, fingerprint_code, Loc, Origin, Scan, ScanOptions};
use yonk_core::dupes::{similarity, DupesOptions, DEFAULT_MIN_TOKENS, DEFAULT_THRESHOLD};
use yonk_core::parse::names_key;
use yonk_core::Language;

/// Version of the `--json` report.
pub(crate) const SCHEMA_VERSION: u32 = 1;
/// Exit code with `--check` when duplicates span this worktree and another.
const EXIT_DUPES: u8 = 2;
/// Exit code on error (main maps errors to 2, which `--check` reserves).
const EXIT_ERROR: u8 = 1;

#[derive(Args, Debug)]
pub struct DupesArgs {
    /// Only report groups with a function in these files or directories.
    pub paths: Vec<String>,
    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,
    /// Similarity (0..1) at or above which functions are duplicates.
    // Checked at run time, so a bad value exits 1, not 2 like `--check`.
    #[arg(long, default_value_t = DEFAULT_THRESHOLD)]
    pub threshold: f64,
    /// Ignore functions with fewer normalised tokens.
    #[arg(long, default_value_t = DEFAULT_MIN_TOKENS)]
    pub min_tokens: usize,
    /// Scan only this worktree, not other worktrees and local branches.
    #[arg(long)]
    pub no_branches: bool,
    /// Do not read or write the fingerprint cache.
    #[arg(long)]
    pub no_cache: bool,
    /// Also report duplicates entirely within this worktree.
    #[arg(long)]
    pub all: bool,
    /// Also skip paths matching this gitignore-style pattern (repeatable;
    /// added to `.yonkignore` and the built-in fixture/vendor excludes).
    #[arg(long, value_name = "PATTERN")]
    pub exclude: Vec<String>,
    /// Do not skip test fixtures and vendored code by default (`fixtures/`,
    /// `testdata/`, `vendor/`, `third_party/`, `node_modules/`, `*.min.js`).
    #[arg(long)]
    pub no_default_excludes: bool,
    /// List functions similar to this one: `<path>::<name>`.
    #[arg(long, value_name = "PATH::NAME", conflicts_with = "code")]
    pub similar_to: Option<String>,
    /// List functions similar to each function of this source (`-` = stdin).
    #[arg(long, value_name = "FILE|-")]
    pub code: Option<String>,
    /// Language of `--code`: a name (`python`), extension (`ts`) or path.
    #[arg(long, requires = "code")]
    pub lang: Option<String>,
    /// Exit 2 when a function here duplicates one in another worktree or
    /// branch (with --similar-to/--code: when anything matches).
    #[arg(long)]
    pub check: bool,
    /// With --check: the main line to take the merge base with, for repos
    /// whose main line is not origin/main, main or master.
    // Checked at run time (not `requires`), so misuse exits 1, not 2.
    #[arg(long, value_name = "REF")]
    pub base: Option<String>,
    /// Read a pre-edit hook payload (JSON) on stdin and warn when the edit
    /// adds a function similar to one that already exists. Prints hook JSON
    /// or nothing; always exits 0.
    #[arg(long)]
    pub from_hook: bool,
}

impl Default for DupesArgs {
    fn default() -> Self {
        DupesArgs {
            paths: Vec::new(),
            json: true,
            threshold: DEFAULT_THRESHOLD,
            min_tokens: DEFAULT_MIN_TOKENS,
            no_branches: false,
            no_cache: false,
            all: false,
            exclude: Vec::new(),
            no_default_excludes: false,
            similar_to: None,
            code: None,
            lang: None,
            check: false,
            base: None,
            from_hook: false,
        }
    }
}

fn check_threshold(t: f64) -> Result<()> {
    if !(0.0..=1.0).contains(&t) {
        bail!("--threshold expects a number from 0 to 1, got {t}");
    }
    Ok(())
}

pub fn run(args: DupesArgs) -> Result<ExitCode> {
    if args.from_hook {
        return Ok(crate::dupes_hook::run());
    }
    match run_inner(&args) {
        Ok(found) => Ok(ExitCode::from(if args.check && found {
            EXIT_DUPES
        } else {
            0
        })),
        Err(err) => {
            eprintln!("yonk dupes: {err:#}");
            Ok(ExitCode::from(EXIT_ERROR))
        }
    }
}

/// Print the report; true when `--check` should fail.
fn run_inner(args: &DupesArgs) -> Result<bool> {
    check_threshold(args.threshold)?;
    if args.base.is_some() && !args.check {
        bail!("--base only applies with --check");
    }
    let cwd = std::env::current_dir().context("reading the current directory")?;
    if let Some(base) = &args.base {
        check_base_ref(&cwd, base)?;
    }
    if let Some(code) = &args.code {
        let (lang, src) = read_code(&cwd, code, args.lang.as_deref())?;
        let v = similar_to_code(&cwd, lang, &src, args.threshold, args.min_tokens)?;
        let found = v["functions"]
            .as_array()
            .is_some_and(|f| f.iter().any(has_matches));
        print_value(&v, args.json, print_code);
        return Ok(found);
    }
    let scan = scan(&cwd, args)?;
    if let Some(target) = &args.similar_to {
        let v = similar_to(&cwd, &scan, target, args)?;
        print_value(&v, args.json, print_similar);
        return Ok(has_matches(&v));
    }
    let (mut v, spans_here) = groups_report(&cwd, &scan, args);
    let fail = if args.check && spans_here {
        check_added_here(&scan, args, &mut v)?
    } else {
        if args.check {
            mark_none_failing(&mut v);
        }
        spans_here
    };
    print_value(&v, args.json, print_groups);
    Ok(fail)
}

/// The `--check` rule for groups: a reported group fails only when its
/// member here is a function this branch added or changed since its merge
/// base with the main line (`yonk_core::dupes::since`), and it has a member
/// in another worktree or branch. An old function of `main` that another
/// branch copied is that branch's drift. The main line is `--base`, else
/// the first of `DEFAULT_BASES` that exists. Without a default base ref, or
/// when git fails, every function here counts (the stricter rule), with a
/// warning; an unknown `--base` ref is an error.
///
/// Marks the report (bead yonk-ey0a): each member here gets `added_here`
/// (whether it counts as added), each group `fails_check`, so an agent
/// reads which groups failed without redoing the rule.
fn check_added_here(scan: &Scan, args: &DupesArgs, v: &mut Value) -> Result<bool> {
    use yonk_core::dupes::since::{added_since_base, DEFAULT_BASES};
    let explicit;
    let bases = match args.base.as_deref() {
        Some(b) => {
            explicit = [b];
            &explicit[..]
        }
        None => DEFAULT_BASES,
    };
    let warning = match added_since_base(&scan.top, bases, !args.no_cache) {
        Ok(Some(added)) => {
            return Ok(mark_check(v, |m| {
                m["start_line"]
                    .as_u64()
                    .and_then(|l| u32::try_from(l).ok())
                    .is_some_and(|l| added.contains(s(m, "path"), s(m, "name"), l))
            }))
        }
        Ok(None) => match args.base.as_deref() {
            Some(b) => bail!("--base: unknown ref {b:?}"),
            None => format!(
                "--check: no base ref found (tried {}; pass --base <ref>); every function here counts as added",
                DEFAULT_BASES.join(", ")
            ),
        },
        Err(e) => format!("--check: {e}; every function here counts as added"),
    };
    if let Some(w) = v["warnings"].as_array_mut() {
        w.push(json!(warning));
    } else {
        v["warnings"] = json!([warning]);
    }
    Ok(mark_check(v, |_| true))
}

/// Mark each group with `fails_check`: a member here that counts as added
/// (per `added`) and a member in another worktree or branch. In groups with
/// such another member, each member here gets `added_here`. True when any
/// group fails.
fn mark_check(v: &mut Value, added: impl Fn(&Value) -> bool) -> bool {
    let mut any = false;
    for g in v["groups"].as_array_mut().into_iter().flatten() {
        let members = g["members"].as_array_mut();
        let members = members.map(Vec::as_mut_slice).unwrap_or_default();
        let other = members.iter().any(|m| s(m, "origin") != "here");
        let mut mine = false;
        if other {
            for m in members.iter_mut().filter(|m| s(m, "origin") == "here") {
                let a = added(m);
                mine |= a;
                m["added_here"] = json!(a);
            }
        }
        let fails = mine && other;
        g["fails_check"] = json!(fails);
        any |= fails;
    }
    any
}

/// Without a group that spans this worktree and another source, `--check`
/// passes: every group is marked as not failing.
fn mark_none_failing(v: &mut Value) {
    for g in v["groups"].as_array_mut().into_iter().flatten() {
        g["fails_check"] = json!(false);
    }
}

/// Fail early on an unknown `--base` ref, so a typo errors even when no
/// group would reach the `--check` rule.
fn check_base_ref(repo: &Path, base: &str) -> Result<()> {
    let ok = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "-q", &format!("{base}^{{commit}}")])
        .current_dir(repo)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .context("running git")?
        .success();
    if !ok {
        bail!("--base: unknown ref {base:?}");
    }
    Ok(())
}

fn has_matches(v: &Value) -> bool {
    v["matches"].as_array().is_some_and(|m| !m.is_empty())
}

fn print_value(v: &Value, json: bool, text: fn(&Value)) {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&crate::json_out::stamp("dupes", v.clone()))
                .unwrap_or_else(|_| "{}".to_string())
        );
        return;
    }
    for w in v["warnings"].as_array().into_iter().flatten() {
        eprintln!("warning: {}", w.as_str().unwrap_or_default());
    }
    text(v);
}

fn scan(repo: &Path, args: &DupesArgs) -> Result<Scan> {
    let opts = ScanOptions {
        repo: repo.to_path_buf(),
        dupes: DupesOptions {
            min_tokens: args.min_tokens,
            threshold: args.threshold,
        },
        branches: !args.no_branches,
        cache: !args.no_cache,
        exclude: Exclude {
            defaults: !args.no_default_excludes,
            patterns: args.exclude.clone(),
            ..Exclude::default()
        },
    };
    build_index(&opts).map_err(|e| anyhow!(e).context("scanning for duplicate functions"))
}

/// The group report of `--json` for `repo` (paths in `args.paths` are
/// relative to `repo`). `args.json` and `args.check` are ignored.
#[allow(dead_code)] // entry point for the MCP server
pub(crate) fn report_json(repo: &Path, args: &DupesArgs) -> Result<String> {
    check_threshold(args.threshold)?;
    let scan = scan(repo, args)?;
    let (v, _) = groups_report(repo, &scan, args);
    Ok(serde_json::to_string_pretty(&crate::json_out::stamp(
        "dupes", v,
    ))?)
}

/// Functions of this repo's worktrees and branches similar to each function
/// of `code` (the `--code` report): `{version, threshold, min_tokens,
/// checked, functions: [{name, kind, start_line, end_line, matches}],
/// warnings}`. Uses the cache and scans other worktrees and branches.
pub(crate) fn similar_to_code(
    repo: &Path,
    lang: Language,
    code: &str,
    threshold: f64,
    min_tokens: usize,
) -> Result<Value> {
    check_threshold(threshold)?;
    let args = DupesArgs {
        threshold,
        min_tokens,
        ..DupesArgs::default()
    };
    let scan = scan(repo, &args)?;
    let opts = DupesOptions {
        min_tokens,
        threshold,
    };
    let functions: Vec<Value> = fingerprint_code(lang, code, &opts)
        .iter()
        .map(|f| {
            let matches: Vec<Value> = scan
                .index
                .similar(&f.print, threshold)
                .into_iter()
                .filter_map(|(i, s)| scan.index.get(i).map(|e| member(&e.loc, s)))
                .collect();
            json!({
                "name": f.name,
                "kind": yonk_core::radar::kind_name(f.kind),
                "start_line": f.lines.0,
                "end_line": f.lines.1,
                "matches": matches,
            })
        })
        .collect();
    let mut v = header(&scan, &args);
    v["functions"] = Value::Array(functions);
    v["warnings"] = json!(scan.warnings);
    Ok(v)
}

/// `version`, `threshold`, `min_tokens` and `checked` of every report.
fn header(scan: &Scan, args: &DupesArgs) -> Value {
    json!({
        "version": SCHEMA_VERSION,
        "threshold": args.threshold,
        "min_tokens": args.min_tokens,
        "checked": {
            "worktrees": scan.worktrees,
            "branches": scan.branches,
            "files": scan.files,
            "functions": scan.index.len(),
            "excluded": scan.excluded,
        },
    })
}

/// A location as JSON, plus its similarity.
fn member(loc: &Loc, similarity: f64) -> Value {
    let mut v = serde_json::to_value(loc).unwrap_or_else(|_| json!({}));
    v["similarity"] = json!((similarity * 1000.0).round() / 1000.0);
    v
}

/// The group report, and whether a reported group spans this worktree and
/// another source (the `--check` rule).
fn groups_report(cwd: &Path, scan: &Scan, args: &DupesArgs) -> (Value, bool) {
    let filters: Vec<String> = args
        .paths
        .iter()
        .map(|p| {
            crate::blame::repo_relative(cwd, &scan.top, p)
                .trim_end_matches('/')
                .to_string()
        })
        .collect();
    let touches = |path: &str| {
        filters.is_empty()
            || filters.iter().any(|f| {
                f.is_empty()
                    || f == "."
                    || path == f
                    || path
                        .strip_prefix(f.as_str())
                        .is_some_and(|r| r.starts_with('/'))
            })
    };
    let all = args.all;
    let pairs = scan.index.pairs(args.threshold, |a: &Loc, b: &Loc| {
        (a.path != b.path || a.name != b.name)
            && (all || a.origin != Origin::Here || b.origin != Origin::Here)
    });
    let entries = scan.index.entries();
    let mut groups: Vec<(bool, Vec<usize>)> = Vec::new();
    for mut g in scan.index.groups(&pairs) {
        if !g.iter().any(|&i| touches(&entries[i].loc.path)) {
            continue;
        }
        g.sort_by(|&a, &b| {
            let (x, y) = (&entries[a].loc, &entries[b].loc);
            (x.origin, &x.branch, &x.path, x.start_line).cmp(&(
                y.origin,
                &y.branch,
                &y.path,
                y.start_line,
            ))
        });
        let first = &entries[g[0]].loc;
        let cross = g.iter().any(|&i| !entries[i].loc.same_source(first));
        groups.push((cross, g));
    }
    // Across sources first, then largest, then scan order.
    groups.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.len().cmp(&a.1.len())));
    let mut spans_here = false;
    let groups: Vec<Value> = groups
        .into_iter()
        .map(|(cross, g)| {
            let here = g.iter().any(|&i| entries[i].loc.origin == Origin::Here);
            let other = g.iter().any(|&i| entries[i].loc.origin != Origin::Here);
            spans_here |= here && other;
            let first = &entries[g[0]].print;
            let members: Vec<Value> = g
                .iter()
                .map(|&i| member(&entries[i].loc, similarity(first, &entries[i].print)))
                .collect();
            json!({ "cross_source": cross, "members": members })
        })
        .collect();
    let mut v = header(scan, args);
    v["groups"] = Value::Array(groups);
    v["warnings"] = json!(scan.warnings);
    (v, spans_here)
}

/// The `--similar-to` report.
fn similar_to(cwd: &Path, scan: &Scan, target: &str, args: &DupesArgs) -> Result<Value> {
    let Some((path, name)) = target
        .split_once("::")
        .filter(|(p, n)| !p.is_empty() && !n.is_empty())
    else {
        bail!("--similar-to expects <path>::<name>, got {target:?}");
    };
    let path = crate::blame::repo_relative(cwd, &scan.top, path);
    let file = scan.top.join(&path);
    let lang = Language::from_path(Path::new(&path))
        .ok_or_else(|| anyhow!("{path}: not a supported language"))?;
    let src = std::fs::read_to_string(&file).with_context(|| format!("reading {path}"))?;
    let any_size = DupesOptions {
        min_tokens: 1,
        threshold: args.threshold,
    };
    let fns = fingerprint_code(lang, &src, &any_size);
    let f = fns
        .iter()
        .find(|f| f.name == name)
        .or_else(|| fns.iter().find(|f| names_key(&path, &f.name, name)))
        .ok_or_else(|| anyhow!("no function or method {name:?} in {path}"))?;
    let matches: Vec<Value> = scan
        .index
        .similar(&f.print, args.threshold)
        .into_iter()
        .filter_map(|(i, s)| scan.index.get(i).map(|e| (&e.loc, s)))
        .filter(|(loc, _)| !(loc.path == path && loc.name == f.name))
        .map(|(loc, s)| member(loc, s))
        .collect();
    let mut v = header(scan, args);
    v["target"] = json!({
        "path": path,
        "name": f.name,
        "kind": yonk_core::radar::kind_name(f.kind),
        "start_line": f.lines.0,
        "end_line": f.lines.1,
    });
    v["matches"] = Value::Array(matches);
    v["warnings"] = json!(scan.warnings);
    Ok(v)
}

/// The `--code` source and its language.
fn read_code(cwd: &Path, code: &str, lang: Option<&str>) -> Result<(Language, String)> {
    let src = if code == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .context("reading --code from stdin")?;
        s
    } else {
        let p = cwd.join(code);
        std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?
    };
    let lang = match lang {
        Some(l) => language(l).ok_or_else(|| anyhow!("--lang {l:?}: unknown language"))?,
        None if code != "-" => Language::from_path(&PathBuf::from(code))
            .ok_or_else(|| anyhow!("{code}: not a supported language (pass --lang)"))?,
        None => bail!("--code - needs --lang (for example --lang ts)"),
    };
    Ok((lang, src))
}

/// A language from a name (`python`), an extension (`ts`, `.ts`) or a path.
pub(crate) fn language(s: &str) -> Option<Language> {
    Language::from_name(&s.to_ascii_lowercase())
        .or_else(|| Language::from_path(Path::new(s)))
        .or_else(|| Language::from_path(Path::new(&format!("x.{}", s.trim_start_matches('.')))))
}

// ---------------------------------------------------------------------------
// Text output.

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

/// `path::name  L12-30  (branch agent/x, worktree /p)`.
fn describe(m: &Value) -> String {
    let source = match s(m, "origin") {
        "here" => format!("here, branch {}", s(m, "branch")),
        "worktree" => format!("branch {}, worktree {}", s(m, "branch"), s(m, "worktree")),
        _ => format!("branch {}", s(m, "branch")),
    };
    format!(
        "{}::{}  L{}-{}  ({source})",
        s(m, "path"),
        s(m, "name"),
        m["start_line"],
        m["end_line"]
    )
}

fn checked(v: &Value) -> String {
    let c = &v["checked"];
    let excluded = match c["excluded"].as_u64() {
        Some(n) if n > 0 => format!(", {n} excluded file(s)"),
        _ => String::new(),
    };
    format!(
        "checked {} worktree(s), {} branch(es), {} file(s), {} function(s){excluded}",
        c["worktrees"], c["branches"], c["files"], c["functions"]
    )
}

fn print_matches(matches: &Value, indent: &str) {
    for m in matches.as_array().into_iter().flatten() {
        let sim = m["similarity"].as_f64().unwrap_or_default();
        println!("{indent}{sim:.2}  {}", describe(m));
    }
}

fn print_groups(v: &Value) {
    let groups = v["groups"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let cross = groups.iter().filter(|g| g["cross_source"] == true).count();
    if groups.is_empty() {
        println!("no duplicate functions ({})", checked(v));
        return;
    }
    println!(
        "{} group(s) of duplicate functions, {cross} across worktrees or branches ({})",
        groups.len(),
        checked(v)
    );
    for (n, g) in groups.iter().enumerate() {
        let members = &g["members"];
        let len = members.as_array().map_or(0, Vec::len);
        let tag = if g["cross_source"] == true {
            ", across sources"
        } else {
            ""
        };
        let fails = if g["fails_check"] == true {
            ", fails --check"
        } else {
            ""
        };
        println!("\ngroup {} ({len} functions{tag}{fails}):", n + 1);
        print_matches(members, "  ");
    }
}

fn print_similar(v: &Value) {
    let t = &v["target"];
    let n = v["matches"].as_array().map_or(0, Vec::len);
    println!(
        "{}::{}  L{}-{}: {n} similar function(s) ({})",
        s(t, "path"),
        s(t, "name"),
        t["start_line"],
        t["end_line"],
        checked(v)
    );
    print_matches(&v["matches"], "  ");
}

fn print_code(v: &Value) {
    let fns = v["functions"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if fns.is_empty() {
        println!("no function large enough to compare ({})", checked(v));
        return;
    }
    for f in fns {
        let n = f["matches"].as_array().map_or(0, Vec::len);
        println!(
            "{}  L{}-{}: {n} similar function(s)",
            s(f, "name"),
            f["start_line"],
            f["end_line"]
        );
        print_matches(&f["matches"], "  ");
    }
    println!("({})", checked(v));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_must_be_a_fraction() {
        assert!(check_threshold(0.5).is_ok());
        assert!(check_threshold(1.5).is_err());
        assert!(check_threshold(f64::NAN).is_err());
    }

    #[test]
    fn language_by_name_extension_or_path() {
        assert_eq!(language("python"), Some(Language::Python));
        assert_eq!(language("ts"), Some(Language::TypeScript));
        assert_eq!(language(".go"), Some(Language::Go));
        assert_eq!(language("src/a.js"), Some(Language::JavaScript));
        assert_eq!(language("nope"), None);
    }

    #[test]
    fn describe_names_the_source() {
        let m = json!({"origin": "worktree", "branch": "agent/x", "worktree": "/p",
            "path": "a.ts", "name": "f", "start_line": 3, "end_line": 9});
        assert_eq!(describe(&m), "a.ts::f  L3-9  (branch agent/x, worktree /p)");
        let m = json!({"origin": "here", "branch": "main", "path": "a.ts", "name": "f",
            "start_line": 1, "end_line": 2});
        assert_eq!(describe(&m), "a.ts::f  L1-2  (here, branch main)");
    }
}
