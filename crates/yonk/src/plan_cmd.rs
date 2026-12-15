//! `yonk plan --tasks tasks.json`: before any code exists, predict which
//! tasks will touch the same functions and suggest an order. Bead
//! yonk-dff.12; the planning itself is `yonk_core::plan`.
//!
//! Exit codes: 0 with a plan (overlaps are advice, not failures), 2 on error.

use std::path::PathBuf;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use clap::Args;
use yonk_core::plan::{self, EntityIndex, Plan};

#[derive(Args, Debug)]
pub struct PlanArgs {
    /// Task list: JSON (`[{"title", "paths", "symbols"}]` or `{"tasks": [...]}`)
    /// or markdown (one list item per task, with `paths:` / `symbols:` lines).
    /// `-` reads standard input.
    #[arg(long)]
    pub tasks: PathBuf,
    /// Repository to index (default: the git top level of the current
    /// directory, else the current directory).
    #[arg(long)]
    pub repo: Option<PathBuf>,
    /// Print the plan as JSON.
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: PlanArgs) -> Result<ExitCode> {
    let text = if args.tasks.as_os_str() == "-" {
        std::io::read_to_string(std::io::stdin()).context("reading tasks from stdin")?
    } else {
        std::fs::read_to_string(&args.tasks)
            .with_context(|| format!("reading {}", args.tasks.display()))?
    };
    let tasks = plan::parse_tasks(&text).with_context(|| args.tasks.display().to_string())?;
    let repo = match args.repo {
        Some(r) => r,
        None => repo_root()?,
    };
    // Only symbols need the parsed repo; a paths-only list skips the parse.
    let needs_index = tasks
        .iter()
        .any(|t| !t.symbols.is_empty() || t.title.contains('`'));
    let index = if needs_index {
        EntityIndex::from_repo(&repo)?
    } else {
        EntityIndex::default()
    };
    let plan = plan::plan(&tasks, &index);
    if args.json {
        let doc = serde_json::to_value(&plan).context("serialising the plan")?;
        println!(
            "{}",
            serde_json::to_string_pretty(&crate::json_out::stamp("plan", doc))?
        );
    } else {
        print!("{}", render(&plan));
    }
    Ok(ExitCode::SUCCESS)
}

fn repo_root() -> Result<PathBuf> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&cwd)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());
    Ok(top.map(PathBuf::from).unwrap_or(cwd))
}

fn render(plan: &Plan) -> String {
    use std::fmt::Write;
    let title = |id: &str| {
        plan.tasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.title.as_str())
            .unwrap_or("")
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} tasks in {} group{} ({} pair{} to serialise)",
        plan.tasks.len(),
        plan.groups.len(),
        if plan.groups.len() == 1 { "" } else { "s" },
        plan.serialize.len(),
        if plan.serialize.len() == 1 { "" } else { "s" },
    );
    for (i, group) in plan.groups.iter().enumerate() {
        let _ = writeln!(out, "\nGroup {} (run in parallel):", i + 1);
        for id in group {
            let _ = writeln!(out, "  {id}  {}", title(id));
        }
    }
    if !plan.serialize.is_empty() {
        let _ = writeln!(out, "\nSerialise:");
        for o in &plan.serialize {
            let _ = writeln!(
                out,
                "  {} before {}: {}",
                o.first,
                o.then,
                o.reasons.join(", ")
            );
        }
    }
    if !plan.unmapped.is_empty() {
        let _ = writeln!(
            out,
            "\nNo paths or symbols (collisions unknown): {}",
            plan.unmapped.join(", ")
        );
    }
    out
}
