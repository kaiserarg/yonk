//! Which false clean merges `docs/BENCHMARK.md` leaves open. `readme_stats.rs`
//! checks the README against it, and tests outside this workspace may
//! include this file too, so it depends on `std` alone.

use std::collections::BTreeSet;

pub const BENCHMARK: &str = "docs/BENCHMARK.md";

/// The merge ids in `text`: 12 hex digits in backticks. Yonk builds are cited
/// with 8 or 40, so they don't count.
pub fn merge_ids(text: &str) -> BTreeSet<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .filter(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string)
        .collect()
}

/// The number that `text` starts with, as a word or in digits.
pub fn leading_count(text: &str) -> Option<usize> {
    const WORDS: [&str; 11] = [
        "no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    let word = text.split_whitespace().next()?.to_lowercase();
    match word.as_str() {
        "none" | "zero" => Some(0),
        w => w
            .parse()
            .ok()
            .or_else(|| WORDS.iter().position(|x| *x == w)),
    }
}

/// The bold text that `block` starts with, after any list marker.
pub fn bold_lead(block: &str) -> Option<&str> {
    let rest = block.strip_prefix("- ").unwrap_or(block);
    Some(rest.strip_prefix("**")?.split_once("**")?.0)
}

/// The ids named by a statement of how many merges are open. Reports a
/// statement that is missing, or whose count is not the number of its ids.
pub fn stated_open(
    place: &str,
    statement: Option<(&str, &str)>,
    problems: &mut Vec<String>,
) -> BTreeSet<String> {
    let Some((count, body)) = statement else {
        problems.push(format!("{place}: not found; was it reworded?"));
        return BTreeSet::new();
    };
    let ids = merge_ids(body);
    match leading_count(count) {
        None => problems.push(format!("{place}: no count at the start of \"{count}\"")),
        Some(n) if n != ids.len() => problems.push(format!(
            "{place}: says {n} open but names {} ({ids:?})",
            ids.len()
        )),
        Some(_) => {}
    }
    ids
}

/// The false clean merges of Yonk that `docs/BENCHMARK.md` leaves open. Its
/// sections run from newest to oldest and are never rewritten, so:
/// - the newest "**False clean merges: N open.**" bullet lists those of the
///   human merges;
/// - each "| Yonk | false clean |" table row adds one from the agent PRs;
/// - a newer block that starts with bold text saying a "false clean merge" is
///   "closed" closes the ids it names;
/// - a heading with "no open false clean merge" closes everything below it.
///
/// `blocks` are the file's paragraphs, list items, table rows and headings,
/// each joined onto one line, as the caller splits them.
pub fn open_in_benchmark(
    blocks: impl IntoIterator<Item = String>,
    problems: &mut Vec<String>,
) -> BTreeSet<String> {
    let mut open = BTreeSet::new();
    let mut closed = BTreeSet::new();
    let mut listed = false;
    for block in blocks {
        if block.starts_with('#') && block.contains("no open false clean merge") {
            return open;
        }
        let lead = bold_lead(&block).unwrap_or_default();
        let mut found = BTreeSet::new();
        if let Some(count) = lead.strip_prefix("False clean merges: ") {
            if !listed {
                listed = true;
                found = stated_open(BENCHMARK, Some((count, &block)), problems);
            }
        } else if lead.contains("false clean merge") && lead.contains("closed") {
            closed.extend(merge_ids(&block));
        } else if block.starts_with("| Yonk | false clean |") {
            found = merge_ids(&block);
            if found.is_empty() {
                problems.push(format!("{BENCHMARK}: no merge id in the row \"{block}\""));
            }
        }
        open.extend(found.difference(&closed).cloned());
    }
    if !listed {
        problems.push(format!(
            "{BENCHMARK}: no \"**False clean merges: N open.**\" bullet found; was it reworded?"
        ));
    }
    open
}
