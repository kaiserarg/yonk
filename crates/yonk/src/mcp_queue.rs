//! The MCP tool `queue`: what happened to a pull request in the merge queue.
//!
//! Read only. It runs `yonk queue status [--pr N] --json` and says the same in
//! fewer bytes (for a pause or an outage also the text of `status`, for its
//! words); joining and leaving the queue stay on the command line. The
//! answer is plain text of at most [`MAX_BYTES`] bytes, cut at a line (one
//! line per entry), and then names the command that prints the rest. The tool
//! is left out of `tools/list` (no room in its byte budget, see `mcp::UNLISTED`)
//! and documented in `docs/mcp.md`.

use serde_json::{json, Value};
use yonk_core::queue::{git::Git, state};

use crate::mcp::{run_self, Tool};

/// The longest answer.
const MAX_BYTES: usize = 2_000;
/// The longest line: one long reason must not push out the lines after it.
const MAX_LINE: usize = 300;

type Res<T> = std::result::Result<T, String>;

/// The queue tool, appended to the MCP registry.
pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "queue",
        description: "Read the merge queue, or what happened to pull request `pr`.",
        input_schema: || json!({ "type": "object", "properties": { "pr": { "type": "integer" } } }),
        handler: queue_tool,
    }]
}

fn queue_tool(args: &Value) -> Res<String> {
    let pr = match args.get("pr") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .filter(|n| *n > 0)
                .ok_or("`pr` must be a positive integer")?,
        ),
    };
    let remote = match args.get("remote") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        // A leading `-` would be read by git as an option.
        Some(Value::String(s)) if !s.starts_with('-') => Some(s.as_str()),
        Some(_) => return Err("`remote` must be a remote's name or URL".to_string()),
    };

    let mut argv = vec!["queue".to_string()];
    argv.extend(remote.map(|r| format!("--remote={r}")));
    argv.push("status".to_string());
    // The command that prints everything this answer may have to leave out.
    let mut full = "yonk queue".to_string();
    if let Some(r) = remote {
        full.push_str(&format!(" --remote {r}"));
    }
    full.push_str(" status");
    if let Some(pr) = pr {
        argv.extend(["--pr".to_string(), pr.to_string()]);
        full.push_str(&format!(" --pr {pr}"));
    }
    let stdout = |argv: &[String]| -> Res<String> {
        let out = run_self(argv, None)?;
        match out.ok {
            true => Ok(out.stdout),
            false => Err(clip(out.error_text().trim())),
        }
    };
    let json_argv = [argv.as_slice(), &["--json".to_string()]].concat();
    let doc: Value = serde_json::from_str(&stdout(&json_argv)?)
        .map_err(|e| format!("reading the output of `{full} --json`: {e}"))?;
    // A pull request that has left the queue has no place to keep.
    let queued = pr.map_or(true, |pr| {
        list(&doc["entries"]).iter().any(|e| e["pr"] == pr)
    });
    let mut notices = Vec::new();
    if queued {
        // The words of `status`: it writes the times, and knows which pull
        // request a draining queue still lands.
        let said = match doc["pause"].is_null() && doc["outage"].is_null() {
            true => String::new(),
            false => stdout(&argv)?,
        };
        notices = notice_lines(&doc, pr, &said);
    }

    let lines = match pr {
        Some(pr) => pr_lines(&doc, pr, &full),
        None if is_empty(&doc) && !has_queue(remote)? => vec![
            "no merge queue here: there is no refs/yonk/queue (nothing was ever queued)"
                .to_string(),
        ],
        None => queue_lines(&doc),
    };
    notices.extend(lines);
    Ok(cap(&notices, &full))
}

fn is_empty(doc: &Value) -> bool {
    list(&doc["entries"]).is_empty() && list(&doc["log"]).is_empty() && doc["main_broken"].is_null()
}

/// Whether the queue ref exists: `status` shows a missing one as empty.
fn has_queue(remote: Option<&str>) -> Res<bool> {
    let repo =
        std::env::current_dir().map_err(|e| format!("reading the current directory: {e}"))?;
    let stored = state::load(&Git { repo }, remote).map_err(|e| e.to_string())?;
    Ok(stored.commit.is_some())
}

/// Why nothing may happen for a while: a pause, an outage and what `pr` waits
/// for, each on one line that ends with what to do. `said` is what `yonk queue
/// status` printed; it is empty without a pause or an outage.
fn notice_lines(doc: &Value, pr: Option<u64>, said: &str) -> Vec<String> {
    let find = |starts: &[&str]| {
        said.lines()
            .find(|l| starts.iter().any(|s| l.starts_with(s)))
    };
    let mut lines = Vec::new();
    let pause = &doc["pause"];
    let words = match pr {
        Some(_) => find(&["Paused: ", "Draining: "]),
        None => find(&["the queue is paused"]),
    };
    if let (false, Some(words)) = (pause.is_null(), words) {
        let advice = match pr {
            Some(pr) if words.starts_with("Draining: ") => {
                format!("do nothing, #{pr} was queued before and still lands")
            }
            Some(pr) => format!(
                "do nothing, #{pr} keeps its place but does not land until the queue is resumed"
            ),
            None if pause["drain"].is_null() => {
                "do nothing, a queued pull request keeps its place".to_string()
            }
            None => "do nothing, those queued before still land, later ones keep their place"
                .to_string(),
        };
        lines.push(advised(words, &advice));
    }
    let outage = &doc["outage"];
    if let (false, Some(words)) = (outage.is_null(), find(&["waiting: CI "])) {
        let words = format!("{words}: {}", text(&outage["reason"]));
        lines.push(advised(&words, "do nothing, the place is kept"));
    }
    if let Some(reason) = doc["pr_status"]["waiting"].as_str() {
        let words = format!("Waiting: {reason}");
        lines.push(advised(&words, "its place is kept"));
    }
    lines
}

/// `words`, cut so that the whole line with `advice` is at most [`MAX_LINE`].
fn advised(words: &str, advice: &str) -> String {
    let end = format!(" ({advice})");
    let words = clip_to(words, MAX_LINE.saturating_sub(end.len()));
    format!("{words}{end}")
}

fn queue_lines(doc: &Value) -> Vec<String> {
    let entries = list(&doc["entries"]);
    let mut lines = Vec::new();
    lines.extend(broken_line(doc));
    if entries.is_empty() {
        lines.push("the queue is empty".to_string());
        return lines;
    }
    lines.push(format!("{} queued", entries.len()));
    // A paused queue may have none.
    if doc["pause"].is_null() || !list(&doc["next_batch"]).is_empty() {
        // The queue's state doesn't say whether a runner is on.
        lines.push(format!(
            "next batch (being tested if a runner is on): {}",
            numbers(&doc["next_batch"])
        ));
    }
    for split in list(&doc["splits"]) {
        lines.push(format!("split off a failed batch: {}", numbers(split)));
    }
    lines.push("waiting, in order:".to_string());
    for (i, e) in entries.iter().enumerate() {
        let touches: Vec<String> = list(&e["touches"])
            .iter()
            .map(|t| match t["entity"].as_str() {
                Some(name) => format!("{}:{name}", text(&t["path"])),
                None => text(&t["path"]).to_string(),
            })
            .collect();
        let pr = &e["pr"];
        let urgent = if is_urgent(doc, pr) { " urgent" } else { "" };
        lines.push(format!(
            "{}. #{pr} {}{urgent} {}",
            i + 1,
            short(&e["head"]),
            touches.join(" ")
        ));
    }
    lines
}

fn pr_lines(doc: &Value, pr: u64, full: &str) -> Vec<String> {
    let status = &doc["pr_status"];
    let (event, failure) = (&status["event"], &status["failure"]);
    let entries = list(&doc["entries"]);
    let mut lines = Vec::new();
    if let Some(at) = entries.iter().position(|e| e["pr"] == pr) {
        let head = short(&entries[at]["head"]);
        let urgent = if is_urgent(doc, &json!(pr)) {
            ", urgent"
        } else {
            ""
        };
        lines.push(format!(
            "#{pr} is queued at {head}{urgent}: place {} of {}",
            at + 1,
            entries.len()
        ));
        if list(&doc["next_batch"]).iter().any(|n| *n == pr) {
            lines.push("it is in the next batch".to_string());
        }
        lines.extend(broken_line(doc));
        repair_line(status, &mut lines);
        if !failure.is_null() {
            lines.push("it was sent back before it was queued again:".to_string());
            failure_lines(failure, full, &mut lines);
        }
    } else if event["event"] == "landed" {
        lines.push(format!("#{pr} landed as {}", text(&event["commit"])));
        if list(&event["prs"]).len() > 1 {
            lines.push(format!("in one batch: {}", numbers(&event["prs"])));
        }
        repair_line(status, &mut lines);
    } else {
        lines.push(format!("#{pr} was sent back"));
        repair_line(status, &mut lines);
        if let Some(reason) = event["reason"].as_str() {
            lines.push(format!("reason: {reason}"));
        }
        failure_lines(failure, full, &mut lines);
    }
    lines
}

/// The kind, the clash, the log's command and then the failed tests of a
/// stored failure, which may be `null`: then only the command.
fn failure_lines(failure: &Value, full: &str, lines: &mut Vec<String>) {
    if let Some(kind) = failure["stage"].as_str() {
        lines.push(format!("kind: {kind}"));
    }
    let clash = &failure["clash"];
    match (clash["pr"].as_u64(), clash["function"].as_str()) {
        (Some(pr), Some(f)) => lines.push(format!("clashed with #{pr} in {f}")),
        (Some(pr), None) => lines.push(format!("clashed with #{pr}")),
        (None, Some(f)) => lines.push(format!("clashed in {f}")),
        (None, None) => {}
    }
    lines.push(format!("show the log: {full}"));
    let tests = list(&failure["tests"]);
    if !tests.is_empty() {
        lines.push("failed tests:".to_string());
    }
    for t in tests {
        let error = list(&t["errors"]).first().map_or("", text);
        let sep = if error.is_empty() { "" } else { ": " };
        lines.push(format!("- {}{sep}{error}", text(&t["name"])));
    }
    if let Some(n) = failure["tests_omitted"].as_u64().filter(|n| *n > 0) {
        lines.push(format!("{n} more failed tests are not listed"));
    }
}

fn broken_line(doc: &Value) -> Option<String> {
    let main = &doc["main_broken"];
    (!main.is_null()).then(|| {
        format!(
            "held: main is broken at {}: {}",
            short(&main["commit"]),
            text(&main["reason"])
        )
    })
}

fn repair_line(status: &Value, lines: &mut Vec<String>) {
    if let Some(repair) = status["repair"].as_str() {
        lines.push(format!("repair: {repair}"));
    }
}

fn is_urgent(doc: &Value, pr: &Value) -> bool {
    list(&doc["urgent"]).contains(pr)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn short(v: &Value) -> String {
    text(v).chars().take(10).collect()
}

fn numbers(v: &Value) -> String {
    let prs: Vec<String> = list(v).iter().map(|n| format!("#{n}")).collect();
    prs.join(" ")
}

/// `line` on one line of at most [`MAX_LINE`] bytes.
fn clip(line: &str) -> String {
    clip_to(line, MAX_LINE)
}

/// [`clip`] with a limit of its own, of at least the bytes of `…`.
fn clip_to(line: &str, max: usize) -> String {
    let mut line = line.replace(['\n', '\r'], " ");
    if line.len() > max {
        let mut end = max.saturating_sub('…'.len_utf8());
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        line.truncate(end);
        line.push('…');
    }
    line
}

/// The lines, clipped, as one text of at most [`MAX_BYTES`] bytes. What does
/// not fit is left out from a whole line on, and counted.
fn cap(lines: &[String], full: &str) -> String {
    let lines: Vec<String> = lines.iter().map(|l| clip(l)).collect();
    let whole = lines.join("\n");
    if whole.len() <= MAX_BYTES {
        return whole;
    }
    let note = |left: usize| clip(&format!("{left} more lines: run `{full}`"));
    // Room for the note with the largest count it can have.
    let room = MAX_BYTES - note(lines.len()).len() - 1;
    let mut out = String::new();
    let mut kept = 0;
    for line in &lines {
        if out.len() + line.len() + 1 > room {
            break;
        }
        out.push_str(line);
        out.push('\n');
        kept += 1;
    }
    out.push_str(&note(lines.len() - kept));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_cuts_at_a_line_and_stays_within_the_budget() {
        for (count, width) in [(1, 5_000), (40, 49), (40, 50), (500, 7), (9, 400)] {
            let lines = vec!["é".repeat(width / 2); count];
            let out = cap(&lines, "yonk queue status");
            assert!(out.len() <= MAX_BYTES, "{count}x{width}: {}", out.len());
            let kept = out.lines().filter(|l| l.starts_with('é')).count();
            let whole = clip(&lines[0]);
            assert!(
                out.lines().take(kept).all(|l| l == whole),
                "{count}x{width}"
            );
            if kept < count {
                let note = format!("{} more lines: run `yonk queue status`", count - kept);
                assert!(out.ends_with(&note), "{count}x{width}: {out}");
            }
        }
    }

    #[test]
    fn bad_arguments_are_errors() {
        for args in [
            json!({"pr": 0}),
            json!({"pr": -1}),
            json!({"pr": "7"}),
            json!({"remote": "--upload-pack=x"}),
            json!({"remote": true}),
        ] {
            assert!(queue_tool(&args).is_err(), "{args}");
        }
    }

    /// A failure with every part, and the other lines a real queue rarely has.
    #[test]
    fn a_sent_back_pr_says_kind_clash_log_and_tests() {
        let doc = json!({"entries": [], "pr_status": {
            "repair": "could not repair it",
            "event": {"event": "ejected", "pr": 7, "reason": "tests\nfailed"},
            "failure": {"stage": "semantic-check", "clash": {"pr": 3, "function": "a.ts:f"},
                "tests": [{"name": "t1", "errors": ["boom", "more"]}, {"name": "t2"}],
                "tests_omitted": 2},
        }});
        assert_eq!(
            pr_lines(&doc, 7, "yonk queue status --pr 7")
                .iter()
                .map(|l| clip(l))
                .collect::<Vec<_>>(),
            [
                "#7 was sent back",
                "repair: could not repair it",
                "reason: tests failed",
                "kind: semantic-check",
                "clashed with #3 in a.ts:f",
                "show the log: yonk queue status --pr 7",
                "failed tests:",
                "- t1: boom",
                "- t2",
                "2 more failed tests are not listed",
            ]
        );
    }

    #[test]
    fn a_held_queue_says_why() {
        let doc = json!({
            "entries": [{"pr": 2, "head": "abcdef012345", "touches": [{"path": "a", "entity": null}]}],
            "urgent": [2], "next_batch": [2], "splits": [[2]],
            "main_broken": {"commit": "0123456789abcdef", "reason": "npm test failed"},
        });
        assert_eq!(
            queue_lines(&doc),
            [
                "held: main is broken at 0123456789: npm test failed",
                "1 queued",
                "next batch (being tested if a runner is on): #2",
                "split off a failed batch: #2",
                "waiting, in order:",
                "1. #2 abcdef0123 urgent a",
            ]
        );
    }
}
