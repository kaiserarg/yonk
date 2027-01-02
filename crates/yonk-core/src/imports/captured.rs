//! An import that only one side added, above new code of the other side that
//! means a builtin or a global by that name.
//!
//! ```text
//! base                ours                theirs
//! import json         import json         import json
//!                                         from mo import open
//! def old(): ...      def old(): ...      def old(): ...
//!                     def top():          def both(): ...
//!                         return open("f")
//! ```
//!
//! Only theirs changed the import block, so
//! [`merge_imports`](super::merge_imports) is never asked, and `top` would call
//! mo's `open`. The same goes for two blocks that merge clean line by line.
//! [`conflicts`] reads the whole merged file instead, whichever path made it,
//! and asks [`captures`] about each of its imports. It is asked only where Git
//! conflicts somewhere in the file.

use super::{captures, Block, Syntax};
use crate::merge::whole_conflict;
use crate::parse::{parse_entities, Parsed};
use crate::{line, Entity, EntityKind, Language};

/// What is wrong with a clean merge.
pub(crate) enum Captured {
    /// The merge with each such import in a conflict, and how many there are.
    Conflict(String, usize),
    /// An import that can't be told apart from others: the whole file must
    /// conflict.
    Unplaced,
}

/// Whether the clean merge `merged` of `files` (`[base, ours, theirs]`) has an
/// import of a name that the other side's new code reads without importing it.
/// A version with an import block that does not split into statements has no
/// answer: `None`.
pub(crate) fn conflicts(
    lang: Language,
    files: [&str; 3],
    parses: [&Parsed; 3],
    merged: &str,
    opts: &line::MergeOptions,
) -> Option<Captured> {
    let syn = Syntax::of(lang)?;
    let of = |i: usize| all_imports(syn, files[i], &parses[i].entities);
    let blocks = [of(0)?, of(1)?, of(2)?];
    let [base, ours, theirs] = &blocks;
    // Whether `imports` takes a name from the new code of the side `reader`,
    // as if the other side had no code. What that side's code says is read
    // once, however often this is asked.
    let mut codes = [None, None];
    let mut takes = |imports: &Block, reader: usize| {
        let blocks = [base, &blocks[reader], base];
        let files = [files[0], files[reader], ""];
        captures((lang, syn), imports, blocks, files, &mut codes[reader - 1])
    };
    // Nearly every merge ends here. What the merge imports, a side imports.
    let readers = [(1, theirs), (2, ours)].map(|(reader, other)| takes(other, reader));
    if readers == [false, false] {
        return None;
    }
    let result = parse_entities(lang, merged).ok()?;
    let Some(result) = all_imports(syn, merged, &result) else {
        return Some(Captured::Unplaced);
    };
    let mut text = String::with_capacity(merged.len() + 256);
    let (mut from, mut count) = (0, 0);
    for stmt in &result.stmts {
        let alone = Block {
            prefix: "",
            items: Vec::new(),
            stmts: vec![stmt.clone()],
            suffix: "",
        };
        let took = [0, 1].map(|i| readers[i] && takes(&alone, i + 1));
        if took == [false, false] {
            continue;
        }
        // The statement as another version has it; empty when that has none,
        // or has one that the merge kept as well.
        let before = |version: &Block| -> Option<String> {
            let mut same = version
                .stmts
                .iter()
                .filter(|s| s.key == stmt.key && !result.stmts.iter().any(|r| r.text == s.text));
            let found = same.next().map_or("", |s| s.text);
            same.next().is_none().then(|| found.to_owned())
        };
        let side = |i: usize| match took[i] {
            true => before(&blocks[i + 1]),
            false => Some(stmt.text.to_owned()),
        };
        let (Some(was), Some(ours), Some(theirs)) = (before(base), side(0), side(1)) else {
            return Some(Captured::Unplaced);
        };
        // `stmt.text` is a part of `merged`.
        let at = stmt.text.as_ptr() as usize - merged.as_ptr() as usize;
        text.push_str(merged.get(from..at)?);
        whole_conflict(&mut text, opts, &was, &ours, &theirs);
        from = at + stmt.text.len();
        count += 1;
    }
    if count == 0 {
        return None;
    }
    text.push_str(merged.get(from..)?);
    Some(Captured::Conflict(text, count))
}

/// The statements of every import block of `file` as one block. `None` when one
/// of them does not split into statements.
fn all_imports<'a>(syn: Syntax, file: &'a str, entities: &[Entity]) -> Option<Block<'a>> {
    let mut all = Block {
        prefix: "",
        items: Vec::new(),
        stmts: Vec::new(),
        suffix: "",
    };
    for e in entities.iter().filter(|e| e.kind == EntityKind::Import) {
        // To the end of its last line, as `split` needs it.
        let end = match file.get(..e.span.end)?.ends_with('\n') {
            true => e.span.end,
            false => e.span.end + file.get(e.span.end..)?.find('\n')? + 1,
        };
        let block = Block::split(syn, file.get(e.span.start..end)?)?;
        all.stmts.extend(block.stmts);
    }
    Some(all)
}
