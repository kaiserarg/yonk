//! `yonk stats`: local merge totals, tokens saved by agent views, a README
//! badge and a shareable SVG card ([`card`]). Also the merge driver's and
//! the agent views' best-effort recorders. No telemetry: the data never leaves
//! `<git-common-dir>/yonk/stats.jsonl`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Args;
use yonk_core::merge::{MergeReport, MergeStrategy};
use yonk_core::stats::{self, Period, Record, Totals};
use yonk_core::Language;

mod card;

#[derive(Args, Debug)]
pub struct StatsArgs {
    /// Print a shields.io badge (markdown) showing conflicts avoided.
    #[arg(long, conflicts_with_all = ["json", "card"])]
    pub badge: bool,
    /// Print a `yonk/stats` JSON document (see docs/EMBEDDING.md).
    #[arg(long, conflicts_with = "card")]
    pub json: bool,
    /// Print a shareable SVG card (1200x630) of what yonk saved. Built from
    /// local stats only; nothing is uploaded.
    #[arg(long)]
    pub card: bool,
    /// Write the card to this file instead of stdout.
    #[arg(long, short, value_name = "FILE", requires = "card")]
    pub output: Option<PathBuf>,
    /// Time window: week, month or all. Default: week for --card, all otherwise.
    #[arg(long, value_name = "PERIOD", value_parser = parse_period)]
    pub period: Option<Period>,
}

fn parse_period(s: &str) -> std::result::Result<Period, String> {
    s.parse()
}

pub fn run(args: StatsArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading current directory")?;
    let dir = common_dir(&cwd).context("not inside a git repository")?;
    let path = stats::stats_path(&dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let period = args
        .period
        .unwrap_or(if args.card { Period::Week } else { Period::All });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let totals = stats::aggregate_since(&text, period.since(now));
    if args.card {
        let svg = card::render(&totals, period);
        match &args.output {
            Some(out) => {
                std::fs::write(out, svg).with_context(|| format!("writing {}", out.display()))?;
                eprintln!("wrote {}", out.display());
            }
            None => print!("{svg}"),
        }
    } else if args.badge {
        println!("{}", stats::badge_markdown(&totals));
    } else if args.json {
        crate::json_out::print(&crate::json_out::stats(&totals));
    } else {
        print!("{}", render(&totals));
    }
    Ok(ExitCode::SUCCESS)
}

fn render(t: &Totals) -> String {
    let mut s = format!(
        "merges:             {}\n\
         clean:              {}\n\
         with conflicts:     {}\n\
         merges saved:       {} (a line merge would have conflicted)\n\
         conflicts avoided:  {}\n\
         conflicts left:     {}\n",
        t.merges, t.clean, t.conflicted, t.merges_saved, t.conflicts_avoided, t.conflicts_left
    );
    if t.entity_merges > 0 {
        s.push_str(&format!(
            "entity merges:      {} ({} entities, {} changed on both sides, {} conflicted)\n",
            t.entity_merges, t.entities, t.entities_changed_both, t.entities_conflicted
        ));
    }
    if t.breaks_caught > 0 {
        s.push_str(&format!("breaks caught:      {}\n", t.breaks_caught));
    }
    if t.clean_merges_refused > 0 {
        s.push_str(&format!(
            "refused clean:      {} (git merges clean, yonk kept the conflict: an edit against a delete, or overlapping edits)\n",
            t.clean_merges_refused
        ));
    }
    if t.git_text_taken > 0 {
        s.push_str(&format!(
            "git's text taken:   {} (git and yonk both merged clean, with different texts)\n",
            t.git_text_taken
        ));
    }
    if t.views > 0 {
        s.push_str(&format!(
            "tokens saved:       ~{} ({} agent view{}: {} bytes printed, ~{} for the git equivalent; 1 token ~ {} bytes)\n",
            t.tokens_saved(),
            t.views,
            if t.views == 1 { "" } else { "s" },
            t.view_bytes,
            t.view_git_bytes,
            stats::BYTES_PER_TOKEN,
        ));
    }
    if !t.by_language.is_empty() {
        s.push_str("by language:\n");
        for (k, b) in &t.by_language {
            s.push_str(&format!(
                "  {k:<12} {} merges, {} conflicts avoided\n",
                b.merges, b.conflicts_avoided
            ));
        }
    }
    if t.skipped_lines > 0 {
        s.push_str(&format!("skipped {} malformed line(s)\n", t.skipped_lines));
    }
    s
}

fn common_dir(cwd: &Path) -> Option<PathBuf> {
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    stats::find_git_common_dir(
        cwd,
        env("GIT_COMMON_DIR").as_deref(),
        env("GIT_DIR").as_deref(),
    )
}

/// Record one finished merge. Best effort: every failure is ignored, so stats
/// can never change or fail a merge. `line_conflicts` runs git's line merge
/// on the same inputs; it is called only when the report doesn't already
/// know the answer (an entity merge that added, deleted, moved or renamed
/// something), so most merges pay for no second merge.
pub fn record_merge(logical: &Path, report: &MergeReport, line_conflicts: impl FnOnce() -> usize) {
    if !stats::enabled(std::env::var("YONK_STATS").ok().as_deref()) {
        return;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let Some(dir) = common_dir(&cwd) else {
        return;
    };
    let conflicts = report.outcome.conflicts();
    let line_conflicts = report
        .line_conflicts
        .unwrap_or_else(|| match report.strategy {
            // Trivial and git-identical merges are clean for git too; a line
            // fallback *is* the line merge.
            MergeStrategy::Trivial | MergeStrategy::GitIdentical => 0,
            MergeStrategy::Line(_) => conflicts,
            MergeStrategy::Entity => line_conflicts(),
        });
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let rec = Record::new(
        ts,
        Language::from_path(logical),
        report.strategy,
        conflicts,
        line_conflicts,
    )
    .with_entities(report.entities)
    .with_breaks(report.breaks)
    .with_refused_clean(report.refused_clean)
    .with_git_text_taken(report.git_text_taken);
    let _ = stats::append(&stats::stats_path(&dir), &rec);
}

/// Record one agent-mode view: `bytes` printed where the equivalent git
/// command would have printed about `git_bytes`. Only agent and JSON output
/// count (a person at a terminal is not paying tokens). Best effort, like
/// [`record_merge`]: every failure is ignored.
pub fn record_view(view: &str, bytes: usize, git_bytes: u64) {
    if !crate::agent_out::mode().is_lean() {
        return;
    }
    if !stats::enabled(std::env::var("YONK_STATS").ok().as_deref()) {
        return;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let Some(dir) = common_dir(&cwd) else {
        return;
    };
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let rec = stats::ViewRecord::new(ts, view, bytes as u64, git_bytes);
    // Under `--budget`/`--cursor` this is the paging child: its stdout is
    // the whole output, not what reaches the agent. Hand the record to the
    // parent, which records it with the bytes of the page it printed.
    if let Some(side) = crate::agent_out::page_views_file() {
        let _ = stats::append_view(side, &rec);
        return;
    }
    let _ = stats::append_view(&stats::stats_path(&dir), &rec);
}

/// Env var the paging parent sets on its child: a file where the child's
/// [`record_view`] writes its view records instead of `stats.jsonl`.
pub const PAGE_VIEWS: &str = "YONK_PAGE_VIEWS";

/// The paging parent's half of [`record_view`]: read the views the child
/// handed over in `side` (then delete it) and record them with `printed`,
/// the bytes of the page actually printed, in place of the child's full
/// output. Best effort, like [`record_view`]: every failure is ignored.
///
/// `continuation` is a `--cursor` page. Its views keep their printed bytes
/// but count no git bytes: without yonk the agent would have read git's
/// output once for the whole command, and the first page already counted
/// it. Counting it per page would overstate the tokens saved.
pub fn record_paged_views(side: &Path, printed: usize, continuation: bool) {
    let Ok(text) = std::fs::read_to_string(side) else {
        return;
    };
    let _ = std::fs::remove_file(side);
    let mut views: Vec<stats::ViewRecord> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    if views.is_empty() {
        return;
    }
    scale_to_printed(&mut views, printed as u64);
    if continuation {
        drop_git_estimate(&mut views);
    }
    let Some(dir) = std::env::current_dir().ok().and_then(|c| common_dir(&c)) else {
        return;
    };
    let path = stats::stats_path(&dir);
    for v in &views {
        let _ = stats::append_view(&path, v);
    }
}

/// Share `printed` bytes among `views` in proportion to the bytes each one
/// printed in the child (commands record one view, so it usually gets them
/// all). The shares add up to `printed` exactly.
fn scale_to_printed(views: &mut [stats::ViewRecord], printed: u64) {
    let total: u128 = views.iter().map(|v| u128::from(v.bytes)).sum();
    let mut left = printed;
    let last = views.len().saturating_sub(1);
    for (i, v) in views.iter_mut().enumerate() {
        let share = if i == last {
            left
        } else {
            (u128::from(v.bytes) * u128::from(printed))
                .checked_div(total)
                .map_or(0, |s| u64::try_from(s).unwrap_or(left).min(left))
        };
        v.bytes = share;
        left -= share;
    }
}

/// A `--cursor` page's views: git's estimate was counted on the first page.
fn drop_git_estimate(views: &mut [stats::ViewRecord]) {
    for v in views {
        v.git_bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paged_views_get_the_printed_bytes() {
        let v = |bytes| stats::ViewRecord::new(1, "diff", bytes, 9_000);
        // (child bytes per view, printed) -> recorded bytes per view
        let cases: &[(&[u64], u64, &[u64])] = &[
            (&[5_000], 400, &[400]),
            (&[0], 120, &[120]),
            (&[300, 100], 200, &[150, 50]),
            (&[1, 1, 1], 10, &[3, 3, 4]),
            (&[0, 0], 7, &[0, 7]),
        ];
        for (child, printed, want) in cases {
            let mut views: Vec<_> = child.iter().map(|&b| v(b)).collect();
            scale_to_printed(&mut views, *printed);
            let got: Vec<u64> = views.iter().map(|v| v.bytes).collect();
            assert_eq!(&got, want, "child {child:?} printed {printed}");
            // git's side is untouched.
            assert!(views.iter().all(|v| v.git_bytes == 9_000));
        }
    }

    /// Paging through a whole command counts git's estimate once: the
    /// first page keeps it, `--cursor` pages keep only their bytes. Never
    /// more saved than the same command run unpaged would claim (bead
    /// yonk-2tqw).
    #[test]
    fn continuation_pages_count_git_once() {
        let git = 9_000;
        // page bytes printed, first page first
        let cases: &[&[u64]] = &[&[400], &[400, 400], &[100, 100, 100, 100, 37], &[20; 50]];
        for pages in cases {
            let mut t = stats::Totals::default();
            for (i, &bytes) in pages.iter().enumerate() {
                let mut views = vec![stats::ViewRecord::new(1, "diff", 5_000, git)];
                scale_to_printed(&mut views, bytes);
                if i > 0 {
                    drop_git_estimate(&mut views);
                }
                views.iter().for_each(|v| t.add_view(v));
            }
            let printed: u64 = pages.iter().sum();
            assert_eq!(t.views, pages.len() as u64, "{pages:?}");
            assert_eq!(t.view_bytes, printed, "{pages:?}");
            assert_eq!(t.view_git_bytes, git, "{pages:?}");
            assert_eq!(
                t.tokens_saved(),
                git.saturating_sub(printed) / stats::BYTES_PER_TOKEN,
                "{pages:?}"
            );
        }
    }

    #[test]
    fn render_lists_languages_and_skips() {
        let text = concat!(
            r#"{"outcome":"clean","language":"go","strategy":"entity","conflicts":0,"line_conflicts":2}"#,
            "\nnot json\n"
        );
        let out = render(&stats::aggregate(text));
        assert!(out.contains("conflicts avoided:  2"), "{out}");
        assert!(out.contains("merges saved:       1"), "{out}");
        assert!(out.contains("go"), "{out}");
        assert!(out.contains("skipped 1 malformed"), "{out}");
        // Nothing caught or refused: neither line is shown.
        assert!(!out.contains("breaks caught") && !out.contains("refused clean"));
        // No agent views recorded: no tokens line.
        assert!(!out.contains("tokens saved"), "{out}");
    }

    /// Snapshot of `yonk stats` (text and JSON) with agent views recorded.
    #[test]
    fn stats_snapshot_shows_tokens_saved() {
        let text = concat!(
            r#"{"ts":1,"outcome":"clean","language":"go","strategy":"entity","conflicts":0,"line_conflicts":1}"#,
            "\n",
            r#"{"ts":2,"view":"diff","bytes":310,"git_bytes":5210}"#,
            "\n",
            r#"{"ts":3,"view":"diff:entity","bytes":700,"git_bytes":1400}"#,
            "\n",
        );
        let t = stats::aggregate(text);
        assert_eq!(
            render(&t),
            "merges:             1\n\
             clean:              1\n\
             with conflicts:     0\n\
             merges saved:       1 (a line merge would have conflicted)\n\
             conflicts avoided:  1\n\
             conflicts left:     0\n\
             tokens saved:       ~1400 (2 agent views: 1010 bytes printed, ~6610 for the git equivalent; 1 token ~ 4 bytes)\n\
             by language:\n  \
             go           1 merges, 1 conflicts avoided\n"
        );
        let v = crate::json_out::stats(&t);
        assert_eq!(v["views"], 2);
        assert_eq!(v["view_bytes"], 1010);
        assert_eq!(v["view_git_bytes"], 6610);
        assert_eq!(v["tokens_saved"], 1400);
    }

    #[test]
    fn render_shows_breaks_and_refused_clean_merges_apart() {
        let text = concat!(
            r#"{"outcome":"conflict","language":"ts","strategy":"entity","conflicts":1,"line_conflicts":0,"breaks":1}"#,
            "\n",
            r#"{"outcome":"conflict","language":"python","strategy":"entity","conflicts":1,"line_conflicts":0,"refused_clean":true}"#,
            "\n",
            r#"{"outcome":"conflict","language":"python","strategy":"entity","conflicts":1,"line_conflicts":0,"refused_clean":true}"#,
        );
        let t = stats::aggregate(text);
        let out = render(&t);
        assert!(out.contains("breaks caught:      1\n"), "{out}");
        assert!(out.contains("refused clean:      2 ("), "{out}");
        let v = crate::json_out::stats(&t);
        assert_eq!(v["breaks_caught"], 1);
        assert_eq!(v["clean_merges_refused"], 2);
        assert!(!out.contains("git's text taken"), "{out}");

        let taken = r#"{"outcome":"clean","language":"go","strategy":"git-identical","git_text_taken":true}"#;
        let t = stats::aggregate(taken);
        assert!(render(&t).contains("git's text taken:   1 ("));
        assert_eq!(crate::json_out::stats(&t)["git_text_taken"], 1);
    }
}
