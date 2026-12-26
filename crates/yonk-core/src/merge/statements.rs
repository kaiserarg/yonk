//! Statement-level merge of one unit both sides changed, where the two
//! sides' edits touch different statements whose lines are adjacent (bead
//! yonk-he0h, class `disjoint_statements` of `docs/bench/SAME_ENTITY.md`).
//! Git's line merge, like xdiff, conflicts on changes that touch without an
//! unchanged line between them: ours inserts a statement right before the
//! one theirs rewrites, or edits the statement right after theirs' edit.
//!
//! Here the unit's line diffs (base to ours, base to theirs) are taken apart
//! into hunks. When no hunk of one side overlaps a hunk of the other, and at
//! every place where two of them touch the boundary is provably a boundary
//! between two statements in all three versions, the hunks are applied
//! together. Anything in doubt returns `None` and the caller keeps the line
//! merge's conflict. A wrong clean merge is the worst outcome, so each
//! touching pair must pass every one of these checks:
//!
//! 1. **No overlap.** The base ranges the two hunks replace don't overlap,
//!    and they are not two insertions at the same place (their order would
//!    be a guess). Identical hunks on both sides are taken once.
//! 2. **One reading.** No hunk of a side deletes a line that is still in
//!    that side, or inserts a line that was already in base: then the
//!    lines base and the side share appear in the same order and number in
//!    both, and every minimal diff has these hunks. With repeated lines
//!    (`x = x + 1`, `}`) the diff could put a hunk elsewhere, and the two
//!    sides may have changed one and the same line. One exception (Go): the
//!    blank lines above a rewritten `if` header may repeat a blank line of
//!    base, as nothing hangs on which blank line is which. Such a hunk merges
//!    only as the condition of check 3.
//!
//!    **No slide.** The diff could not have placed either hunk one line
//!    over, across the boundary (an inserted line equal to its neighbour):
//!    the adjacency would then be an artefact of the alignment. And a pure
//!    insertion only touches a rewrite whose order against it is provable
//!    (bead yonk-e6qb): the rewrite's old and new lines split into whole
//!    statements, and the statement next to the insertion (the first one
//!    when the insertion is before the rewrite, the last one when after)
//!    is one statement rewritten in place: same indentation, and the same
//!    target or callee (its head, without `const`/`let`/`var`/`await` or a
//!    compound operator; `return` and `throw` match themselves), or the
//!    same tokens but for one identifier with an identifier in common. No
//!    other statement of the old or new lines may match it. Any other
//!    rewrite may be read as an insertion at the same spot plus a
//!    deletion, and the order of the two insertions would be a guess.
//! 3. **Statement boundary.** In base and in both sides, at the boundary:
//!    no string or comment is open, the innermost open bracket is a block's
//!    `{` (or none; always none in Python), the last code line before it
//!    ends a statement (`;` or `}` in TS/JS; a complete logical line in
//!    Python; Go's automatic semicolon rule) or opens a block that neither
//!    hunk changed, and the first code line after it starts a statement (an
//!    identifier that does not continue the previous one, such as `else` or
//!    `catch`) or closes the block. The open-bracket stack is the same in
//!    all three versions.
//!
//!    **Or a condition and its body** ([`condition_and_body`], bead
//!    yonk-ccmsd.7): one side rewrites the header of an `if`, the other only
//!    changes literal values in the lines after it. The header is on one
//!    line; in Go it may span several ([`Version::go_if_header`]) and have
//!    comments and blank lines above it that change with it. The proof rests
//!    on what the body edit can't do. Every hunk of the other side,
//!    touching or not, must
//!    - replace each line with one line that differs only in its literals
//!      (numbers, strings, `true`, `nil` and the like, and how many there
//!      are) and is a whole statement by itself, not a header, an
//!      assignment, an index or a conditional expression ([`value_edit`]).
//!      It then reads the same names, makes the same calls and leaves the
//!      block in the same way as before, so nothing that the old condition
//!      guarded is newly relied on;
//!    - use no name the condition binds, gains or loses, and no value either
//!      condition tests, nor a part or the owner of one;
//!    - use no other member of the owner of a tested value (`m.has(k)` and
//!      `m.get("a")`);
//!    - change no literal when the condition's literals change too, and add
//!      or drop none that either condition holds (`k == "a"` and
//!      `emit("a")`);
//!    - change no number when either condition compares with `<` or `>` (it
//!      may be the bound);
//!    - not turn a true literal into a false one or back (`return false`,
//!      when both sides may have fixed the same bug).
//!
//!    The header must stay the header of the same `if`: an identifier in
//!    common, and not the old condition negated or compared the other way,
//!    nor any term of it (`p.x` and `!p.x && p.y`). There is no list of ways
//!    to negate: where an old and a new term read the same value, both must
//!    be in both conditions as they are, bar two proven equivalents and
//!    calls of different functions ([`flips_a_term`]). A conditional expression, or a TS/JS header with a
//!    `/` (a regex, whose text is a literal the lexer can't tell from code),
//!    is refused.
//!    Its side must keep the `else` chain as it was, and edit nothing else
//!    from the header to the line after the end of the `if` (the branches
//!    may have been swapped).
//!
//!    `for` and `while` are left out: their body feeds the next test of the
//!    header.
//! 4. **Whole hunks.** Each hunk's old and new lines are bracket-balanced:
//!    neither side's edit opens or closes a block around the other's. (An
//!    `if` header opens its block before and after the edit; the body edit
//!    is balanced inside it.)
//! 5. **No interaction**, between every hunk of one side and every hunk of
//!    the other, touching or not. No identifier one hunk writes (assigns,
//!    declares, increments), before or after the edit, including the target
//!    of a statement that starts above the hunk or ends below it, and no
//!    identifier its side added to or removed from the unit altogether (a
//!    rename), appears in the statements of the other hunk's new code,
//!    template strings and f-strings included.
//! 6. **No captured statement** (TS/JS), for every hunk, touching or not.
//!    Where a header with no body of its own (`if (x)`, `else`,
//!    `for (..)`, `while (..)`, `do`) is the last code before a hunk ends,
//!    in base or in its side, no hunk of the other side edits anything from
//!    there to the end of the statement that is its body, across comments
//!    and blank lines (bead yonk-lhvf).
//!
//! In Go, a change to a function's result list only is folded into base and
//! the other side when that lets a condition and its body merge
//! ([`fold_signature`]).
//!
//! In Python, one more pair of touching edits merges when all of the above
//! refused ([`dropped_term_and_new_argument`], bead yonk-cw5k9.61): one side
//! drops one term of the `and` condition of an `if`, and the other only adds
//! keyword arguments to the call right below it, each a literal or a name
//! that its own new lines above the `if` set. This path has its own proof:
//!
//! - Check 2a (one reading) is replaced by unique anchors: the old and the
//!   new header and the old call each occur once where they should, so the
//!   edits can't belong to another `if` or call. The other edits go through
//!   the plain line merge with the call as it was, which must be clean, and
//!   the inserted code can't slide: it sets names nobody else has.
//! - Check 5 (no interaction) is asked, more strictly, of everything the
//!   call's side *added* and of the path of the function called (`log`,
//!   `record`), which must be the one the new argument was written for. No
//!   name of it is in either condition or in a statement the other side
//!   changed, `cls` or `func` included ([`python_names`]), and no literal of
//!   it is in the other side's hunks. The unit may not define a function or
//!   class of such a name, whose body could change without naming it, and the
//!   other side may not change the header of a block that sets one
//!   ([`OtherSide::may_change`]). It is not asked of the arguments the call already had.
//!   They are the same in all versions, so the call reads what the side that
//!   dropped the term already made it read.
//! - Two changed statements may still name what the added code reads, never
//!   the function called: an `if` that only loses a term and tests other
//!   members (`request.user`, not the `request.data` that is read), and the
//!   unit's own signature when the parameter is the same in both versions.
//!
//! TS/JS with JSX lines and languages other than TS/JS, Python and Go are
//! never merged here. The result still goes through the caller's result
//! validation (a re-parse and the semantic checks).

use super::line;
use crate::Language;
use std::collections::HashSet;
use std::ops::Range;

/// Lexical family of a language: how strings, comments and statement ends
/// look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Ecma,
    Python,
    Go,
}

fn family_of(lang: Language) -> Option<Family> {
    if lang == Language::Python {
        Some(Family::Python)
    } else if lang == Language::Go {
        Some(Family::Go)
    } else if [Language::TypeScript, Language::Tsx, Language::JavaScript].contains(&lang) {
        Some(Family::Ecma)
    } else {
        None
    }
}

/// One line of a lexed unit.
#[derive(Debug, Clone, Default)]
struct Line {
    /// The line's code, trimmed: comments removed and every string literal
    /// reduced to `""`.
    code: String,
    /// The text of the line's TS/JS template strings and Python f-strings,
    /// whose `${x}` or `{x}` read names that `code` hides.
    interp: String,
    /// Open brackets at the end of the line, outermost first.
    stack: Vec<u8>,
    /// The fewest brackets open at any point of the line (from its start).
    min_depth: usize,
    /// The line ends inside a string or a block comment.
    open: bool,
    /// Python: the line ends with a backslash continuation.
    cont: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Code,
    /// In a string opened by `quote`; `triple` for Python's `'''`/`"""`.
    Str {
        quote: u8,
        triple: bool,
        /// A template string or f-string.
        interp: bool,
    },
    BlockComment,
}

/// Lex `text` into lines. `None` when the brackets don't match (a regex
/// literal or anything else this lexer does not model), so nothing is
/// trusted.
fn lex(text: &str, fam: Family) -> Option<Vec<Line>> {
    let mut out = Vec::new();
    let mut mode = Mode::Code;
    let mut stack: Vec<u8> = Vec::new();
    for raw in text.split_inclusive('\n') {
        let b = raw.trim_end_matches(['\n', '\r']).as_bytes();
        let mut code: Vec<u8> = Vec::with_capacity(b.len());
        let mut min_depth = stack.len();
        let mut interpolated: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            match mode {
                Mode::BlockComment => {
                    if c == b'*' && b.get(i + 1) == Some(&b'/') {
                        mode = Mode::Code;
                        i += 2;
                        continue;
                    }
                }
                Mode::Str {
                    quote,
                    triple,
                    interp,
                } => {
                    if interp {
                        // An escape ends a word: `\n${x}` still reads `x`.
                        interpolated.push(if c == b'\\' { b' ' } else { c });
                    }
                    let raw_go = fam == Family::Go && quote == b'`';
                    if c == b'\\' && !raw_go {
                        i += 2;
                        continue;
                    }
                    if c == quote {
                        if !triple {
                            mode = Mode::Code;
                        } else if b.get(i + 1) == Some(&quote) && b.get(i + 2) == Some(&quote) {
                            mode = Mode::Code;
                            i += 3;
                            continue;
                        }
                    }
                }
                Mode::Code => {
                    let next = b.get(i + 1).copied();
                    match c {
                        b'#' if fam == Family::Python => break,
                        b'/' if fam != Family::Python && next == Some(b'/') => break,
                        b'/' if fam != Family::Python && next == Some(b'*') => {
                            mode = Mode::BlockComment;
                            code.push(b' ');
                            i += 2;
                            continue;
                        }
                        b'\'' | b'"' | b'`' => {
                            if c == b'`' && fam == Family::Python {
                                return None;
                            }
                            let triple = fam == Family::Python
                                && next == Some(c)
                                && b.get(i + 2) == Some(&c);
                            let interp = match fam {
                                Family::Ecma => c == b'`',
                                // `f"…"`, `rf'…'` and the like.
                                Family::Python => code
                                    .iter()
                                    .rev()
                                    .take_while(|b| b.is_ascii_alphabetic())
                                    .any(|b| b.eq_ignore_ascii_case(&b'f')),
                                Family::Go => false,
                            };
                            code.extend_from_slice(b"\"\"");
                            interpolated.push(b' ');
                            mode = Mode::Str {
                                quote: c,
                                triple,
                                interp,
                            };
                            i += if triple { 3 } else { 1 };
                            continue;
                        }
                        b'(' | b'[' | b'{' => stack.push(c),
                        b')' | b']' | b'}' => {
                            let want = match c {
                                b')' => b'(',
                                b']' => b'[',
                                _ => b'{',
                            };
                            if stack.pop() != Some(want) {
                                return None;
                            }
                            min_depth = min_depth.min(stack.len());
                        }
                        _ => {}
                    }
                    code.push(c);
                }
            }
            i += 1;
        }
        // A one-quote string left open at the end of the line: only a
        // backslash continuation (Python, TS/JS) or a template or raw
        // string may span lines.
        let mut cont = false;
        if let Mode::Str { quote, triple, .. } = mode {
            let spans = triple || quote == b'`' || b.last() == Some(&b'\\');
            if !spans {
                return None;
            }
        } else if fam == Family::Python && b.last() == Some(&b'\\') && mode == Mode::Code {
            cont = true;
        }
        let code = String::from_utf8_lossy(&code).trim().to_owned();
        out.push(Line {
            code,
            interp: String::from_utf8_lossy(&interpolated).into_owned(),
            stack: stack.clone(),
            min_depth,
            open: mode != Mode::Code,
            cont,
        });
    }
    Some(out)
}

/// One version of the unit: its lines and their lexing.
struct Version<'a> {
    lines: Vec<&'a str>,
    lexed: Vec<Line>,
    /// Go: the lines of each `if` header, in order, and their code joined
    /// into one line.
    headers: Vec<(Range<usize>, String)>,
}

impl<'a> Version<'a> {
    fn new(text: &'a str, fam: Family) -> Option<Self> {
        let mut v = Version {
            lines: text.split_inclusive('\n').collect(),
            lexed: lex(text, fam)?,
            headers: Vec::new(),
        };
        let mut at = 0;
        while fam == Family::Go && at < v.lexed.len() {
            let header = v.go_if_header(at);
            at = header.as_ref().map_or(at + 1, |(lines, _)| lines.end);
            v.headers.extend(header);
        }
        Some(v)
    }

    /// The whole header of the Go `if` statement (not an `else if`) that
    /// starts on line `at`, through the line that opens its block. `None`
    /// when any of it is in doubt.
    fn go_if_header(&self, at: usize) -> Option<(Range<usize>, String)> {
        let before = self.stack_at(at)?;
        let rest = self.lexed.get(at)?.code.strip_prefix("if")?;
        if !rest.starts_with([' ', '\t', '(']) || !matches!(before.last(), None | Some(b'{')) {
            return None;
        }
        let mut code = String::new();
        for (i, l) in self.lexed.iter().enumerate().skip(at) {
            // A function literal holds statements of its own.
            let nests = |w: &str| w == "func" || (w == "if" && i > at);
            if l.open || l.min_depth < before.len() || tokens(&l.code).any(nests) {
                return None;
            }
            if !code.is_empty() && !l.code.is_empty() {
                code.push(' ');
            }
            code.push_str(&l.code);
            if l.stack.split_last() == Some((&b'{', before)) {
                // gofmt's space tells a block from a literal (`[]int{`).
                let head = code.strip_suffix('{')?;
                let whole = head.ends_with(' ') && !opens_a_block(head);
                return whole.then_some((at..i + 1, code));
            }
            // The line ends a statement, but no block is open yet.
            if l.stack.len() == before.len() && ends_statement(&l.code, Family::Go).is_some() {
                return None;
            }
        }
        None
    }

    /// Open brackets right before line `at`, or `None` inside a string or
    /// comment.
    fn stack_at(&self, at: usize) -> Option<&[u8]> {
        match at.checked_sub(1) {
            None => Some(&[]),
            Some(p) => {
                let l = self.lexed.get(p)?;
                (!l.open).then_some(l.stack.as_slice())
            }
        }
    }

    /// Lines `r` hold whole bracket pairs and no open string or comment at
    /// either end.
    fn balanced(&self, r: &Range<usize>) -> bool {
        if r.is_empty() {
            return true;
        }
        let (Some(start), Some(end)) = (self.stack_at(r.start), self.stack_at(r.end)) else {
            return false;
        };
        start == end
            && self.lexed[r.clone()]
                .iter()
                .all(|l| l.min_depth >= start.len())
    }

    /// Lines `r` split into the statements that make them up, at the
    /// bracket depth where `r` starts (a statement nested in a block counts
    /// with its block; in Python a block header counts with the first line
    /// of its body). `None` unless `r` provably starts and ends at statement
    /// boundaries and never leaves its starting depth.
    fn split(&self, r: &Range<usize>, fam: Family) -> Option<Vec<Range<usize>>> {
        let depth = self.stack_at(r.start)?.len();
        // The last code line before `r` ends a statement or opens a block.
        if let Some(prev) = self.lexed[..r.start]
            .iter()
            .rev()
            .find(|l| !l.code.is_empty() || l.open)
        {
            if prev.open || prev.cont || ends_statement(&prev.code, fam).is_none() {
                return None;
            }
        }
        let mut out = Vec::new();
        let mut cur = r.start;
        for i in r.clone() {
            let l = &self.lexed[i];
            if l.min_depth < depth {
                return None;
            }
            if l.stack.len() == depth
                && !l.open
                && !l.cont
                && !l.code.is_empty()
                && matches!(ends_statement(&l.code, fam), Some(End::Statement))
            {
                out.push(cur..i + 1);
                cur = i + 1;
            }
        }
        // Nothing but blank or comment lines after the last statement.
        if self.lexed[cur..r.end]
            .iter()
            .any(|l| !l.code.is_empty() || l.open)
        {
            return None;
        }
        Some(out)
    }

    /// Whether the statement on line `i` goes on to the next line.
    fn continues(&self, i: usize, fam: Family) -> bool {
        let Some(l) = self.lexed.get(i) else {
            return false;
        };
        // The last line of an `if` header: a block follows, not more of it.
        if self
            .headers
            .binary_search_by_key(&(i + 1), |(lines, _)| lines.end)
            .is_ok()
        {
            return false;
        }
        let inside = match fam {
            Family::Python => !l.stack.is_empty(),
            _ => matches!(l.stack.last(), Some(b'(' | b'[')),
        };
        l.open || l.cont || inside || (ends_statement(&l.code, fam).is_none() && !header(&l.code))
    }

    /// The last line before `at` that holds code or part of a string or
    /// comment.
    fn code_before(&self, at: usize) -> Option<usize> {
        (0..at)
            .rev()
            .find(|&i| !self.lexed[i].code.is_empty() || self.lexed[i].open)
    }

    /// Lines `r` widened to the whole statements they are part of, which may
    /// start before `r` or end after it: `const x =` above a changed value,
    /// or `({` … `} = src` over several lines.
    fn whole(&self, r: &Range<usize>, fam: Family) -> Range<usize> {
        let mut start = r.start;
        while let Some(p) = self.code_before(start) {
            if !self.continues(p, fam) {
                break;
            }
            start = p;
        }
        if r.is_empty() && start == r.start {
            return r.clone();
        }
        let mut end = r.end;
        while end < self.lexed.len()
            && self
                .code_before(end)
                .is_some_and(|p| p >= start && self.continues(p, fam))
        {
            end += 1;
        }
        start..end
    }

    /// The names assigned by the statements lines `r` are part of.
    fn targets(&self, r: &Range<usize>, fam: Family, out: &mut HashSet<String>) {
        let Range { start, end } = self.whole(r, fam);
        let mut statement = String::new();
        for i in start..end {
            let code = &self.lexed[i].code;
            // Lines outside the hunk; the hunk's own are read by `writes`.
            if !r.contains(&i) {
                let mut w = HashSet::new();
                assigned(code, &mut w);
                out.extend(w.into_iter().map(str::to_owned));
            }
            statement.push_str(code);
            statement.push(' ');
            if i + 1 == end || (!code.is_empty() && !self.continues(i, fam)) {
                // In Python an `=` inside brackets names an argument.
                let target = assignments(&statement)
                    .find(|&(at, depth)| {
                        fam != Family::Python || depth == 0 || statement[..at].ends_with(':')
                    })
                    .map(|(at, _)| &statement[..at]);
                out.extend(target.into_iter().flat_map(idents).map(str::to_owned));
                statement.clear();
            }
        }
    }

    /// The line of a header with no body of its own (`if (x)`, `else`,
    /// `do` and the like, TS/JS) that is the last code before line `end`:
    /// the next statement, wherever it is, becomes its body.
    fn bare_header(&self, end: usize, fam: Family) -> Option<usize> {
        // Go needs braces; in Python the body is re-indented.
        if fam != Family::Ecma {
            return None;
        }
        let before = self.lexed.get(..end)?;
        let p = before.iter().rposition(|l| !l.code.is_empty())?;
        let code = before[p].code.as_str();
        if matches!(last_word(code), "else" | "do") {
            return Some(p);
        }
        if !code.ends_with(')') {
            return None;
        }
        // The word before the matching `(`, which may be lines above.
        let mut depth = 0usize;
        for i in (0..=p).rev() {
            let code = before[i].code.as_str();
            for (at, c) in code.bytes().enumerate().rev() {
                match c {
                    b')' => depth += 1,
                    b'(' => depth = depth.checked_sub(1)?,
                    _ => continue,
                }
                if depth == 0 {
                    let head = code[..at].trim_end();
                    // The keyword may sit on the line above its `(`.
                    let head = if head.is_empty() {
                        let above = before[..i].iter().rev().find(|l| !l.code.is_empty());
                        above.map_or("", |l| l.code.as_str())
                    } else {
                        head
                    };
                    let word = last_word(head);
                    let is_header = matches!(word, "if" | "for" | "while" | "with")
                        || (word == "await"
                            && last_word(head[..head.len() - word.len()].trim_end()) == "for");
                    return is_header.then_some(p);
                }
            }
        }
        None
    }

    /// The end (exclusive) of the statement that follows the header on
    /// line `p`, or of the unit when no end of it is in sight.
    fn body_end(&self, p: usize, fam: Family) -> usize {
        let depth = self.lexed[p].stack.len();
        let ends = |l: &Line| {
            !l.code.is_empty()
                && (l.stack.len() < depth
                    || (l.stack.len() == depth
                        && !l.open
                        && matches!(ends_statement(&l.code, fam), Some(End::Statement))))
        };
        self.lexed
            .iter()
            .skip(p + 1)
            .position(ends)
            .map_or(self.lexed.len(), |i| p + i + 2)
    }

    /// The open-bracket stack at a statement boundary right before line
    /// `at`, or `None` when it is not provably one. Lines from `hunk` on
    /// (before `at`) belong to the hunk ending there: a block opener among
    /// them was changed, so a statement after it is not apart from it.
    fn boundary(&self, at: usize, hunk: usize, fam: Family) -> Option<&[u8]> {
        let stack = self.stack_at(at)?;
        match (fam, stack.last()) {
            (Family::Python, None) => {}
            (Family::Python, Some(_)) => return None,
            (_, None | Some(b'{')) => {}
            _ => return None,
        }
        // The last code line before the boundary.
        let mut j = at;
        let prev = loop {
            j = j.checked_sub(1)?;
            let l = &self.lexed[j];
            if l.open {
                return None;
            }
            if !l.code.is_empty() {
                break l;
            }
        };
        if prev.cont {
            return None;
        }
        let opener = match ends_statement(&prev.code, fam)? {
            End::Statement => false,
            End::Opener => true,
        };
        if opener && j >= hunk {
            return None;
        }
        // The first code line after it.
        let mut next = None;
        for l in &self.lexed[at..] {
            if !l.code.is_empty() {
                next = Some(l);
                break;
            }
            if l.open {
                return None;
            }
        }
        if let Some(n) = next {
            starts_statement(&n.code, &prev.code, fam).then_some(())?;
        }
        Some(stack)
    }
}

/// The identifier or keyword `code` ends in, empty when it ends otherwise.
fn last_word(code: &str) -> &str {
    code.rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .next()
        .unwrap_or("")
}

enum End {
    Statement,
    /// The line opens a block: `{` after `)` or a block keyword, or a
    /// Python line ending in `:`.
    Opener,
}

/// How the code line `code` ends, if at a statement boundary.
fn ends_statement(code: &str, fam: Family) -> Option<End> {
    let last = *code.as_bytes().last()?;
    let before_brace = || code[..code.len() - 1].trim_end();
    let block_brace = |s: &str| {
        s.is_empty()
            || s.ends_with(')')
            || s.ends_with("=>")
            || ["else", "try", "finally", "do"]
                .iter()
                .any(|k| s == *k || s.ends_with(&format!(" {k}")) || s.ends_with(&format!("}}{k}")))
    };
    match fam {
        Family::Python => match last {
            b':' => Some(End::Opener),
            _ => Some(End::Statement),
        },
        Family::Ecma => match last {
            b';' | b'}' => Some(End::Statement),
            b'{' if block_brace(before_brace()) => Some(End::Opener),
            _ => None,
        },
        Family::Go => match last {
            b'{' if before_brace().ends_with(')') || before_brace().is_empty() => Some(End::Opener),
            b')' | b']' | b'}' | b'"' | b';' => Some(End::Statement),
            b'+' if code.ends_with("++") => Some(End::Statement),
            b'-' if code.ends_with("--") => Some(End::Statement),
            c if c.is_ascii_alphanumeric() || c == b'_' => Some(End::Statement),
            _ => None,
        },
    }
}

/// A block header that `ends_statement` doesn't take for one, such as
/// `func f() int {` or `run(): void {`: it ends in `{`, assigns nothing, and
/// holds a `(` or a declaring keyword. A literal's `key: T{` is not one.
fn header(code: &str) -> bool {
    let Some(before) = code.strip_suffix('{').map(str::trim_end) else {
        return false;
    };
    let named =
        before.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | ')' | ']' | '>'));
    let declares = before.contains('(')
        || before.split_whitespace().any(|w| {
            [
                "func",
                "class",
                "interface",
                "namespace",
                "enum",
                "switch",
                "select",
                "for",
                "if",
            ]
            .contains(&w)
        });
    named && declares && assignments(before).next().is_none()
}

/// Words that continue the statement before them (or its compound
/// statement) when they lead a line.
const CONTINUES: &[&str] = &[
    "else",
    "elif",
    "except",
    "finally",
    "catch",
    "in",
    "of",
    "instanceof",
    "as",
    "satisfies",
    "extends",
    "implements",
    "and",
    "or",
    "is",
    "case",
    "default",
];

/// Whether the code line `code` starts a statement after `prev`, or closes
/// the enclosing block.
fn starts_statement(code: &str, prev: &str, fam: Family) -> bool {
    let first = code.as_bytes()[0];
    if first == b'}' {
        return fam != Family::Python;
    }
    if !(first.is_ascii_alphabetic() || first == b'_' || (first == b'$' && fam == Family::Ecma)) {
        return false;
    }
    let word: &str = code
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .next()
        .unwrap_or("");
    if CONTINUES.contains(&word) {
        return false;
    }
    // `do { ... }` then `while (x);`.
    !(word == "while" && prev.ends_with('}'))
}

/// What a statement's code line starts with up to its first `=`, `(` or
/// `:`: the target it assigns, or the function it calls.
fn head(code: &str) -> &str {
    code.split(['=', '(', ':']).next().unwrap_or("").trim()
}

/// Keywords and receivers that never make two edits interact.
const IGNORED: &[&str] = &[
    "this",
    "self",
    "super",
    "cls",
    "const",
    "let",
    "var",
    "return",
    "if",
    "else",
    "for",
    "while",
    "new",
    "function",
    "await",
    "async",
    "true",
    "false",
    "null",
    "undefined",
    "None",
    "True",
    "False",
    "nil",
    "def",
    "func",
    "in",
    "of",
    "not",
    "and",
    "or",
    "is",
    "typeof",
    "void",
    "pass",
];

/// The identifiers of a code line (words not starting with a digit).
fn idents(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| w.chars().next().is_some_and(|c| !c.is_ascii_digit()))
        .filter(|w| !IGNORED.contains(w))
}

/// The identifiers a code line writes: the left-hand side of an assignment,
/// or the whole line for a declaration-like statement or an increment.
fn writes<'a>(code: &'a str, out: &mut HashSet<&'a str>) {
    const DECLARES: &[&str] = &[
        "for",
        "with",
        "import",
        "from",
        "def",
        "class",
        "function",
        "del",
        "global",
        "nonlocal",
        "func",
        "type",
        "var",
        "let",
        "const",
        "async",
        "export",
        "interface",
        "enum",
    ];
    let first = code
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .next()
        .unwrap_or("");
    if DECLARES.contains(&first) || code.contains("++") || code.contains("--") {
        out.extend(idents(code));
        return;
    }
    assigned(code, out);
}

/// The identifiers left of the first assigning `=` of a code line, and of
/// every later one outside `(` and `[` (`a = b = 0`, `x = 1; y = 2`).
fn assigned<'a>(code: &'a str, out: &mut HashSet<&'a str>) {
    for (n, (at, depth)) in assignments(code).enumerate() {
        if n == 0 || depth == 0 {
            out.extend(idents(&code[..at]));
        }
    }
}

/// Each assigning `=` of `code`: its position and how many `(` and `[` are
/// open there.
fn assignments(code: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let b = code.as_bytes();
    let mut depth = 0usize;
    b.iter().enumerate().filter_map(move |(i, &c)| {
        match c {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if c != b'=' {
            return None;
        }
        let prev = i.checked_sub(1).map(|p| b[p]);
        let next = b.get(i + 1).copied();
        // `==`, `===`, `!=`, `<=`, `>=`, `=>`.
        if next == Some(b'=') || next == Some(b'>') || prev == Some(b'=') {
            return None;
        }
        if matches!(prev, Some(b'!') | Some(b'<') | Some(b'>')) {
            // `<<=` and `>>=` assign; plain `<=`/`>=` compare.
            let shift = i >= 2 && b[i - 2] == prev.unwrap_or(0);
            if !shift {
                return None;
            }
        }
        Some((i, depth))
    })
}

/// A hunk of one side's diff: base lines `base` replaced by the side's
/// lines `new`.
#[derive(Debug, Clone)]
struct Hunk {
    /// 1 ours, 2 theirs; 3 for an identical hunk of both.
    side: usize,
    base: Range<usize>,
    new: Range<usize>,
}

/// Merge `texts` (base, ours, theirs) of one unit statement by statement.
/// `Some` only for a clean result where every pair of touching edits passed
/// the checks of the module doc; `None` otherwise. When that fails, the
/// hunks both sides made identically are folded into base
/// ([`fold_identical`]) and the checks run once more from there; last, the
/// same with a changed Go result list ([`fold_signature`]), only for an `if`
/// condition and its body, and in Python
/// [`dropped_term_and_new_argument`].
pub(super) fn merge(texts: [&str; 3], lang: Language, opts: &line::MergeOptions) -> Option<String> {
    merge_once(texts, lang, opts)
        .or_else(|| {
            let folded = fold_identical(texts, opts.diff_algorithm)?;
            merge_once([&folded, texts[1], texts[2]], lang, opts)
        })
        .or_else(|| {
            if lang != Language::Go {
                return None;
            }
            let [b, o, t] = fold_signature(texts, opts.diff_algorithm)?;
            merge_checked([&b, &o, &t], lang, opts, true)
        })
        .or_else(|| dropped_term_and_new_argument(texts, lang, opts))
}

/// Python (bead yonk-cw5k9.61): one side drops a term of an `and` condition,
/// the other adds keyword arguments to the call right below it. See the
/// module doc; `None` when anything is in doubt.
fn dropped_term_and_new_argument(
    texts: [&str; 3],
    lang: Language,
    opts: &line::MergeOptions,
) -> Option<String> {
    if lang != Language::Python {
        return None;
    }
    let fam = Family::Python;
    let versions = [
        Version::new(texts[0], fam)?,
        Version::new(texts[1], fam)?,
        Version::new(texts[2], fam)?,
    ];
    let hunks = |side: usize| -> Vec<Hunk> {
        line::diff_ranges(texts[0], texts[side], opts.diff_algorithm)
            .into_iter()
            .map(|(base, new)| Hunk { side, base, new })
            .collect()
    };
    let sides = [hunks(1), hunks(2)];
    add_argument([&sides[0], &sides[1]], &versions, texts, opts)
        .or_else(|| add_argument([&sides[1], &sides[0]], &versions, texts, opts))
}

/// [`dropped_term_and_new_argument`] with the hunks of the side that drops
/// the term (`a`) and of the side that adds the arguments (`c`).
fn add_argument(
    [a, c]: [&[Hunk]; 2],
    versions: &[Version; 3],
    texts: [&str; 3],
    opts: &line::MergeOptions,
) -> Option<String> {
    let fam = Family::Python;
    // One pair of hunks touches: the header's, then the call's.
    let mut near = a.iter().flat_map(|x| {
        c.iter()
            .filter(|y| x.base.start <= y.base.end && y.base.start <= x.base.end)
            .map(move |y| (x, y))
    });
    let (p, q) = near.next()?;
    if near.next().is_some()
        || p.base.end != q.base.start
        || [&p.base, &p.new, &q.base, &q.new]
            .iter()
            .any(|r| r.is_empty())
    {
        return None;
    }
    let (base, av, cv) = (&versions[0], versions.get(p.side)?, versions.get(q.side)?);

    // The header: each line of `p` is rewritten in place, the `if` last.
    if p.base.len() != p.new.len() {
        return None;
    }
    let complete = |v: &Version, i: usize| {
        v.stack_at(i).is_some_and(<[u8]>::is_empty)
            && !i.checked_sub(1).is_some_and(|i| v.lexed[i].cont)
            && v.lexed
                .get(i)
                .is_some_and(|l| l.stack.is_empty() && !l.open && !l.cont && !l.code.is_empty())
    };
    let in_place = |(i, j): (usize, usize)| {
        complete(base, i)
            && complete(av, j)
            && indent_of(base.lines[i]) == indent_of(av.lines[j])
            && first_word(&base.lexed[i].code) == first_word(&av.lexed[j].code)
    };
    if !p.base.clone().zip(p.new.clone()).all(in_place) {
        return None;
    }
    let (h0, h1) = (p.base.end.checked_sub(1)?, p.new.end.checked_sub(1)?);
    if_header(base, h0, fam)?;
    if_header(av, h1, fam)?;
    let (old_header, new_header) = (*base.lines.get(h0)?, *av.lines.get(h1)?);
    let headers = [pieces(old_header)?, pieces(new_header)?];
    if !drops_a_term(&headers[0], &headers[1]) {
        return None;
    }

    // The call, the first statement of the block.
    let (old_call, new_call) = (
        base.lines.get(q.base.clone())?,
        cv.lines.get(q.new.clone())?,
    );
    let whole = |v: &Version, r: &Range<usize>| {
        let code = |i: usize| v.lexed.get(i).is_some_and(|l| !l.code.is_empty());
        code(r.start) && code(r.end - 1) && v.split(r, fam).is_some_and(|s| s.len() == 1)
    };
    let indent = indent_of(old_call.first()?);
    if !whole(base, &q.base)
        || !whole(cv, &q.new)
        || indent != indent_of(new_call.first()?)
        || indent.len() <= indent_of(old_header).len()
        || !indent.starts_with(indent_of(old_header))
    {
        return None;
    }
    let (old_code, new_code) = (old_call.concat(), new_call.concat());
    let added = added_arguments(&pieces(&old_code)?, &pieces(&new_code)?)?;

    // Everything else the call's side did: new lines above the `if` that only
    // set new names.
    let known: HashSet<&str> = [base, av]
        .iter()
        .flat_map(|v| &v.lexed)
        .flat_map(python_names)
        .collect();
    let mut set: Vec<(&str, usize)> = Vec::new();
    let mut names: HashSet<&str> = HashSet::new();
    let mut new_paths: HashSet<String> = HashSet::new();
    let mut values: Vec<String> = added.iter().flat_map(|(_, v)| literals(v)).collect();
    for h in c.iter().filter(|h| !std::ptr::eq(*h, q)) {
        if !h.base.is_empty() || h.base.start >= p.base.start {
            return None;
        }
        set.extend(only_sets_names(cv, &h.new, &known)?);
        // The other side leaves the code on either side of them alone.
        let next = (h.base.start..base.lexed.len()).find(|&i| !base.lexed[i].code.is_empty())?;
        let prev = base.code_before(h.base.start).unwrap_or(0);
        if a.iter().any(|x| x.base.end > prev && x.base.start <= next) {
            return None;
        }
        new_paths.extend(paths(cv, h.new.clone()));
        for i in h.new.clone() {
            names.extend(python_names(&cv.lexed[i]));
            values.extend(literals(cv.lines[i]));
        }
    }
    let mut used: Vec<&str> = Vec::new();
    for &(name, value) in &added {
        names.insert(name);
        let literal =
            value.starts_with(['"', '\'']) || value.starts_with(|c: char| c.is_ascii_digit());
        if literal || matches!(value, "True" | "False" | "None") {
            let compares = headers.iter().flatten().any(|w| matches!(*w, "<" | ">"));
            if headers.iter().any(|h| h.contains(&value))
                || (compares && !value.starts_with(['"', '\'']))
            {
                return None;
            }
        } else if set.iter().any(|(n, _)| *n == value) {
            names.insert(value);
            used.push(value);
        } else {
            return None;
        }
    }

    // None of it depends on what the other side changed or the `if` tests.
    if python_names(&base.lexed[h0])
        .chain(python_names(&av.lexed[h1]))
        .any(|w| names.contains(w))
    {
        return None;
    }
    let given = added.iter().map(|(name, _)| name).chain(&used);
    new_paths.extend(given.map(|n| (*n).to_owned()));
    let call = &base.lexed[q.base.clone()];
    let callee: HashSet<&str> = python_words(call.first()?.code.split('(').next()?).collect();
    names.extend(&callee);
    let added = Added {
        names,
        callee,
        paths: new_paths,
    };
    let theirs = OtherSide {
        hunks: a,
        versions: [base, av],
        ifs: [h0, h1],
    };
    if theirs.may_change(&added)? {
        return None;
    }
    for h in a {
        let lines = base.lines[h.base.clone()].iter();
        let mut theirs = lines
            .chain(&av.lines[h.new.clone()])
            .flat_map(|l| literals(l));
        if theirs.any(|l| values.contains(&l)) {
            return None;
        }
    }

    // The block is the same but for its condition.
    let (chain, end) = else_chain(base, &(h0..h0 + 1), fam)?;
    if else_chain(av, &(h1..h1 + 1), fam)?.0 != chain
        || a.iter()
            .any(|h| !std::ptr::eq(h, p) && h.base.end > h0 && h.base.start <= end + 1)
    {
        return None;
    }

    // Each line the proof hangs on is there once.
    let count = |v: &Version, want: &[&str]| {
        let same = |w: &&[&str]| w.iter().zip(want).all(|(a, b)| a.trim() == b.trim());
        v.lines.windows(want.len()).filter(same).count()
    };
    if count(base, &[old_header]) != 1
        || count(cv, &[old_header]) != 1
        || count(av, &[old_header]) != 0
        || count(av, &[new_header]) != 1
        || count(base, old_call) != 1
        || count(av, old_call) != 1
    {
        return None;
    }

    // Merge all but the call, then put the new call in.
    let mut without = cv.lines.get(..q.new.start)?.concat();
    without.push_str(&old_code);
    without.push_str(&cv.lines.get(q.new.end..)?.concat());
    let merged = line::merge_lines_with_options(
        texts[0],
        &without,
        texts[p.side],
        &line::Labels::default(),
        opts,
    );
    if !merged.is_clean() {
        return None;
    }
    let lines: Vec<&str> = merged.text.split_inclusive('\n').collect();
    let mut found = lines
        .windows(old_call.len() + 1)
        .enumerate()
        .filter(|(_, w)| w[0] == new_header && w[1..] == *old_call);
    let (at, _) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let mut out = lines[..=at].concat();
    out.push_str(&new_code);
    out.push_str(&lines[at + 1 + old_call.len()..].concat());

    // The names are set on every way to the `if` in the result, too.
    let result = Version::new(&out, fam)?;
    if else_chain(&result, &(at..at + 1), fam)?.0 != chain {
        return None;
    }
    for name in used {
        let reaches = |&(n, line): &(&str, usize)| {
            n == name && set_until(&result, cv.lines[line], at) == Some(())
        };
        if !set.iter().any(reaches) {
            return None;
        }
    }
    Some(out)
}

/// What the side that adds the arguments relies on.
struct Added<'a> {
    /// Every name of its new code and of the path of the call.
    names: HashSet<&'a str>,
    /// Those of the path of the call.
    callee: HashSet<&'a str>,
    /// The member paths of the new code (see [`paths`]).
    paths: HashSet<String>,
}

impl Added<'_> {
    /// Whether `code`, which holds the names `hit` of [`Added::names`], may
    /// still leave alone all that is relied on: it names nothing of the call,
    /// and reads or passes on other members only. `request.user` is not
    /// `request.data`, but a function given `request` may change both.
    fn apart<'w>(&self, code: &str, mut hit: impl Iterator<Item = &'w str>) -> bool {
        // `paths_in` hides the ignored ones.
        !hit.any(|w| self.callee.contains(w) || IGNORED.contains(&w))
            && !paths_in(code)
                .iter()
                .any(|p| self.paths.iter().any(|q| same_value(p, q)))
    }
}

/// What the side that drops the term did, for [`OtherSide::may_change`]: its
/// hunks, base and its version, and the line of the `if` in each.
struct OtherSide<'v, 'a> {
    hunks: &'v [Hunk],
    versions: [&'v Version<'a>; 2],
    ifs: [usize; 2],
}

impl OtherSide<'_, '_> {
    /// Whether this side may have changed what a name of `added` stands for or
    /// holds. `None` is a yes, too.
    fn may_change(&self, added: &Added) -> Option<bool> {
        let fam = Family::Python;
        let [base, av] = self.versions;
        let names = &added.names;
        let defines = |l: &Line| {
            let words: Vec<&str> = tokens(&l.code).collect();
            words
                .windows(2)
                .any(|w| matches!(w[0], "def" | "class") && names.contains(w[1]))
        };
        if base.lexed.iter().chain(&av.lexed).any(defines) {
            return Some(true);
        }
        for h in self.hunks {
            let old = python_statements(base, base.whole(&h.base, fam));
            let new = python_statements(av, av.whole(&h.new, fam));
            for (v, at, list) in [(base, self.ifs[0], &old), (av, self.ifs[1], &new)] {
                for r in list {
                    let lines = v.lexed.get(r.clone())?;
                    let star = |l: &Line| l.code.ends_with('*') && l.code.contains("import");
                    if lines.iter().any(star) || block_touches(v, r, at, added)? {
                        return Some(true);
                    }
                }
            }
            let hits = |v: &Version, r: &Range<usize>| -> HashSet<String> {
                let lines = v.lexed.get(r.clone()).unwrap_or(&[]).iter();
                let hit = lines.flat_map(python_names).filter(|w| names.contains(w));
                hit.map(str::to_owned).collect()
            };
            // Statement by statement; when they don't pair up, none may hit.
            let paired = old.len() == new.len();
            for (i, r) in old.iter().enumerate() {
                let mut hit = hits(base, r);
                let pair = new.get(i).filter(|_| paired);
                hit.extend(pair.iter().flat_map(|n| hits(av, n)));
                if hit.is_empty() {
                    continue;
                }
                if hit.iter().any(|w| added.callee.contains(w.as_str())) {
                    return Some(true);
                }
                let n = pair?;
                if !self.only_drops_a_term(r, n, &hit, added) && !self.keeps_parameters(r, n, &hit)
                {
                    return Some(true);
                }
            }
            if !paired && new.iter().any(|r| !hits(av, r).is_empty()) {
                return Some(true);
            }
        }
        Some(false)
    }

    /// Statement `old` of base and `new` of this side as [`pieces`]. `None`
    /// with an f-string, a comment or anything else that is not plain.
    fn plain(&self, old: &Range<usize>, new: &Range<usize>) -> Option<[String; 2]> {
        let text = |v: &Version, r: &Range<usize>| {
            let interp = v
                .lexed
                .get(r.clone())?
                .iter()
                .any(|l| !l.interp.trim().is_empty());
            (!interp).then(|| v.lines.get(r.clone()).map(<[&str]>::concat))?
        };
        Some([text(self.versions[0], old)?, text(self.versions[1], new)?])
    }

    /// Whether the statement is the header of an `if` that only loses a term
    /// and is [`Added::apart`].
    fn only_drops_a_term(
        &self,
        old: &Range<usize>,
        new: &Range<usize>,
        hit: &HashSet<String>,
        added: &Added,
    ) -> bool {
        let Some([old, new]) = self.plain(old, new) else {
            return false;
        };
        let (Some(o), Some(n)) = (pieces(&old), pieces(&new)) else {
            return false;
        };
        drops_a_term(&o, &n) && added.apart(&old, hit.iter().map(String::as_str))
    }

    /// Whether the statement is the signature of the function that is the
    /// unit, and each parameter with a name of `hit` is in both versions,
    /// token for token.
    fn keeps_parameters(
        &self,
        old: &Range<usize>,
        new: &Range<usize>,
        hit: &HashSet<String>,
    ) -> bool {
        let own = |v: &Version, r: &Range<usize>, at: usize| {
            let lead = python_statements(v, 0..r.start);
            let decorator = |d: &Range<usize>| v.lexed[d.start].code.starts_with('@');
            let indent = indent_of(v.lines[r.start]);
            // The `if` is in it.
            lead.iter().all(decorator)
                && python_statements(v, r.end..at + 1).iter().all(|s| {
                    let own = indent_of(v.lines[s.start]);
                    own.len() > indent.len() && own.starts_with(indent)
                })
        };
        if !own(self.versions[0], old, self.ifs[0]) || !own(self.versions[1], new, self.ifs[1]) {
            return false;
        }
        let Some([old, new]) = self.plain(old, new) else {
            return false;
        };
        let (Some(o), Some(n)) = (pieces(&old), pieces(&new)) else {
            return false;
        };
        let names_one = |words: &[&str]| words.iter().any(|w| hit.contains(*w));
        let parameters = |words: &[&str]| -> Option<Vec<String>> {
            let from = if words.first() == Some(&"async") {
                1
            } else {
                0
            };
            let ["def", _, "(", rest @ ..] = words.get(from..)? else {
                return None;
            };
            let mut depth = 1usize;
            let close = rest.iter().position(|w| {
                match *w {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                depth == 0
            })?;
            if rest.last() != Some(&":") || names_one(&rest[close..]) {
                return None;
            }
            let list = &rest[..close];
            let mut out = Vec::new();
            let mut start = 0;
            let commas = top_level(list, |w| w[0] == ",");
            for end in commas.into_iter().chain([list.len()]) {
                if names_one(&list[start..end]) {
                    out.push(list[start..end].join(" "));
                }
                start = end + 1;
            }
            out.sort_unstable();
            Some(out)
        };
        parameters(&o).is_some_and(|o| parameters(&n) == Some(o))
    }
}

/// Whether statement `r` of `v` is a block header, not a `def`'s, whose block
/// or a later clause of it (`else`, `except`, `case`) binds a name of `added`
/// or is not [`Added::apart`]: whether that runs may have changed. When the
/// header is above line `at`, the `if`, only up to there; the `if` itself is
/// checked elsewhere. `None` when the lines are not there.
fn block_touches(v: &Version, r: &Range<usize>, at: usize, added: &Added) -> Option<bool> {
    const BINDS: &[&str] = &[
        "for", "with", "import", "from", "def", "class", "del", "global", "nonlocal", "async",
        "except", "case",
    ];
    let first = first_word(&v.lexed.get(r.start)?.code);
    let last = v.lexed.get(r.end.checked_sub(1)?)?;
    // An `async def` counts as any other block.
    if !last.code.ends_with(':') || first == "def" || r.start == at {
        return Some(false);
    }
    let indent = indent_of(v.lines.get(r.start)?);
    let end = if r.start < at { at } else { v.lexed.len() };
    for s in python_statements(v, r.end..end.max(r.end)) {
        let l = v.lexed.get(s.start)?;
        let own = indent_of(v.lines.get(s.start)?);
        let clause = matches!(
            first_word(&l.code),
            "else" | "elif" | "except" | "finally" | "case"
        );
        let inside = own.len() > indent.len() && own.starts_with(indent);
        if !inside && !(clause && own == indent) {
            break;
        }
        let mut code = String::new();
        for l in v.lexed.get(s)? {
            // What an f-string reads, apart from the code around it.
            for part in [&l.code, &l.interp] {
                code.push_str(part);
                code.push(' ');
            }
        }
        let ours = |text: &str| python_words(text).any(|w| added.names.contains(w));
        let binds = if BINDS.contains(&first_word(&code)) || code.contains(":=") {
            ours(&code)
        } else {
            let mut sets = assignments(&code).filter(|(_, depth)| *depth == 0);
            sets.any(|(at, _)| ours(&code[..at]))
        };
        let hit = python_words(&code).filter(|w| added.names.contains(w));
        if binds || (ours(&code) && !added.apart(&code, hit)) {
            return Some(true);
        }
    }
    Some(false)
}

/// Lines `r` of `v`, which start at a statement, split into Python statements
/// (a block's header is one of its own) without the blank and comment lines
/// between them.
fn python_statements(v: &Version, r: Range<usize>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = None;
    for i in r.clone() {
        let Some(l) = v.lexed.get(i) else { break };
        if l.code.is_empty() && !l.open && start.is_none() {
            continue;
        }
        let from = *start.get_or_insert(i);
        if !l.open && !l.cont && l.stack.is_empty() {
            out.push(from..i + 1);
            start = None;
        }
    }
    out.extend(start.map(|from| from..r.end));
    out
}

/// Every name in line `l` of Python source, f-strings included: all words but
/// numbers and Python's own keywords. Unlike [`idents`] it hides no word that
/// another language reserves (`func`, `new`) and no receiver (`self`, `cls`).
fn python_names(l: &Line) -> impl Iterator<Item = &str> {
    python_words(&l.code).chain(python_words(&l.interp))
}

/// The names in `code` (see [`python_names`]).
fn python_words(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| w.chars().next().is_some_and(|c| !c.is_ascii_digit()))
        .filter(|w| !PYTHON_KEYWORDS.contains(w))
}

/// `Some` when the assignment `line` of `v`, there once, has run whenever the
/// code of line `at` runs: no line between them leaves its block or starts a
/// scope.
fn set_until(v: &Version, line: &str, at: usize) -> Option<()> {
    let mut places = (0..v.lines.len()).filter(|&i| v.lines[i] == line);
    let from = places.next()?;
    if places.next().is_some() || from >= at {
        return None;
    }
    let indent = indent_of(line);
    for i in from + 1..=at {
        let code = v.lexed[i].code.as_str();
        // Blank, or the middle of a statement.
        if code.is_empty() || !v.stack_at(i).is_some_and(<[u8]>::is_empty) {
            continue;
        }
        if !indent_of(v.lines[i]).starts_with(indent)
            || code.starts_with('@')
            || matches!(first_word(code), "def" | "class" | "async")
        {
            return None;
        }
    }
    Some(())
}

/// Python's keywords: never the name of a function, an argument or a variable.
const PYTHON_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

/// The tokens of Python source: as [`tokens`], but a string (without its
/// prefix) is one token with its quotes, and so is `1.5`. `None` at a comment,
/// a backslash, triple quotes or a string that doesn't close on its line.
fn pieces(raw: &str) -> Option<Vec<&str>> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let mut rest = raw.trim_start();
    while let Some(c) = rest.chars().next() {
        let len = match c {
            '#' | '\\' => return None,
            '"' | '\'' => {
                let end = rest[1..].find([c, '\\', '\n'])? + 1;
                if !rest[end..].starts_with(c) || (end == 1 && rest[2..].starts_with(c)) {
                    return None;
                }
                end + 1
            }
            _ if word(c) => {
                let number = c.is_ascii_digit();
                rest.find(|d: char| !(word(d) || (number && d == '.')))
                    .unwrap_or(rest.len())
            }
            _ => c.len_utf8(),
        };
        out.push(&rest[..len]);
        rest = rest[len..].trim_start();
    }
    Some(out)
}

/// Whether the `if` header `new` is `old` without exactly one term of its
/// `and`, the others as they were and in order.
fn drops_a_term(old: &[&str], new: &[&str]) -> bool {
    fn operands<'w, 'a>(header: &'w [&'a str]) -> Option<Vec<&'w [&'a str]>> {
        let ["if", test @ .., ":"] = header else {
            return None;
        };
        let other = |w: &[&str]| matches!(w[0], "or" | "," | ":");
        if test.iter().any(|w| matches!(*w, "if" | "else" | "lambda"))
            || test.windows(2).any(|w| w == [":", "="])
            || !top_level(test, other).is_empty()
        {
            return None;
        }
        let mut out = Vec::new();
        let mut from = 0;
        for at in top_level(test, |w| w[0] == "and") {
            out.push(&test[from..at]);
            from = at + 1;
        }
        out.push(&test[from..]);
        out.iter().all(|o| !o.is_empty()).then_some(out)
    }
    let (Some(old), Some(new)) = (operands(old), operands(new)) else {
        return false;
    };
    old.len() == new.len() + 1
        && (0..old.len()).any(|i| old[..i] == new[..i] && old[i + 1..] == new[i..])
}

/// The keyword arguments (name and one-token value) that the call statement
/// `new` has on top of `old`, at least one. `None` when anything else differs,
/// or when either is not one bare call without `*`, `**` and `lambda`.
fn added_arguments<'a>(old: &[&str], new: &[&'a str]) -> Option<Vec<(&'a str, &'a str)>> {
    fn call<'w, 'a>(words: &'w [&'a str]) -> Option<(&'w [&'a str], Vec<&'w [&'a str]>)> {
        let open = words.iter().position(|w| *w == "(")?;
        let (path, args) = (&words[..open], words[open + 1..].strip_suffix(&[")"])?);
        // `f(a)(b)`: the first `(` closes before the end.
        let one = unwrapped(&words[open..]).len() < words.len() - open;
        if !one
            || !is_path(path)
            || path.iter().any(|w| PYTHON_KEYWORDS.contains(w))
            || args.contains(&"lambda")
        {
            return None;
        }
        let mut out = Vec::new();
        let mut from = 0;
        for at in top_level(args, |w| w[0] == ",") {
            out.push(&args[from..at]);
            from = at + 1;
        }
        // Nothing after a trailing comma.
        if from < args.len() {
            out.push(&args[from..]);
        }
        let plain = |a: &&[&str]| a.first().is_some_and(|w| *w != "*");
        out.iter().all(plain).then_some((path, out))
    }
    let ((old_path, old), (new_path, new)) = (call(old)?, call(new)?);
    if old_path != new_path {
        return None;
    }
    let keyword = |a: &[&str]| a.len() > 1 && a[1] == "=";
    let mut taken: HashSet<&str> = old.iter().filter(|a| keyword(a)).map(|a| a[0]).collect();
    let mut kept = old.iter().peekable();
    let mut out = Vec::new();
    for arg in new {
        if kept.next_if(|o| **o == arg).is_some() {
            continue;
        }
        let [name, "=", value] = *arg else {
            return None;
        };
        if !is_name(name) || PYTHON_KEYWORDS.contains(&name) || !taken.insert(name) {
            return None;
        }
        out.push((name, value));
    }
    (kept.next().is_none() && !out.is_empty()).then_some(out)
}

/// The lines `r` that a side inserted, when they hold nothing but blank and
/// comment lines, `name = value` of names not in `known`, and `if`s whose body
/// is only that: the names set whatever happens, each with its line. The code
/// after them must go on in the same block, so that they capture nothing.
fn only_sets_names<'v>(
    v: &'v Version,
    r: &Range<usize>,
    known: &HashSet<&str>,
) -> Option<Vec<(&'v str, usize)>> {
    if !v.stack_at(r.start)?.is_empty() || !v.stack_at(r.end)?.is_empty() {
        return None;
    }
    if v.code_before(r.start).is_some_and(|i| v.lexed[i].cont) {
        return None;
    }
    let next = (r.end..v.lexed.len()).find(|&i| !v.lexed[i].code.is_empty())?;
    let outer = indent_of(v.lines[next]);
    if matches!(
        first_word(&v.lexed[next].code),
        "else" | "elif" | "except" | "finally" | "case"
    ) {
        return None;
    }
    let mut out = Vec::new();
    // Inside an inserted `if`: the indentation of its body, once known.
    let mut body: Option<Option<&str>> = None;
    let mut i = r.start;
    while i < r.end {
        let start = i;
        let mut code = String::new();
        loop {
            let l = v.lexed.get(i).filter(|_| i < r.end)?;
            if l.open || l.cont {
                return None;
            }
            code.push_str(&l.code);
            code.push(' ');
            i += 1;
            if l.stack.is_empty() {
                break;
            }
        }
        let code = code.trim_end();
        if code.is_empty() {
            continue;
        }
        let words: Vec<&str> = tokens(code).collect();
        if words
            .iter()
            .any(|w| matches!(*w, ";" | "await" | "yield" | "lambda"))
            || words.windows(2).any(|w| w == [":", "="])
        {
            return None;
        }
        let indent = indent_of(v.lines[start]);
        let top = indent == outer;
        if top {
            if body == Some(None) {
                return None;
            }
            body = None;
        } else {
            // A line of the body of the `if` above.
            let deeper = indent.len() > outer.len() && indent.starts_with(outer);
            match body? {
                None if deeper => body = Some(Some(indent)),
                Some(own) if own == indent => {}
                _ => return None,
            }
        }
        if top && words[0] == "if" && code.ends_with(':') {
            body = Some(None);
            continue;
        }
        let name = first_word(&v.lexed[start].code);
        // One `=`, right after the name.
        let mut set = assignments(code).filter(|(_, depth)| *depth == 0);
        let (at, _) = set.next()?;
        if set.next().is_some()
            || code[..at].trim_end() != name
            || !is_name(name)
            || PYTHON_KEYWORDS.contains(&name)
            || IGNORED.contains(&name)
            || known.contains(name)
        {
            return None;
        }
        if top {
            out.push((name, start));
        }
    }
    (body != Some(None)).then_some(out)
}

/// Bead yonk-8pj0 (Chart.js 148c66f, `core.title.js`): base with every
/// hunk that both sides made identically (same base lines, same new lines)
/// applied, or `None` when there is none. Both sides hold such a change, so
/// base with it applied is an ancestor of both as good as base; merging
/// from there drops the shared hunk from both diffs. That matters for
/// check 2 (one reading): a shared new function body that repeats base's
/// `}` lines no longer stops the merge of two other edits far from it, and
/// the other hunks are still checked, now against the folded base.
fn fold_identical(texts: [&str; 3], alg: line::DiffAlgorithm) -> Option<String> {
    let [b, o, t] = texts;
    fn lines(s: &str) -> Vec<&str> {
        s.split_inclusive('\n').collect()
    }
    let (bl, ol, tl) = (lines(b), lines(o), lines(t));
    let theirs = line::diff_ranges(b, t, alg);
    let mut out = String::with_capacity(b.len() + 64);
    let mut at = 0;
    let mut folded = false;
    for (ob, on) in line::diff_ranges(b, o, alg) {
        let same = |(tb, tn): &(Range<usize>, Range<usize>)| {
            *tb == ob && tl.get(tn.clone()) == ol.get(on.clone())
        };
        if !theirs.iter().any(same) {
            continue;
        }
        bl.get(at..ob.start)?.iter().for_each(|l| out.push_str(l));
        ol.get(on)?.iter().for_each(|l| out.push_str(l));
        at = ob.end;
        folded = true;
    }
    bl.get(at..)?.iter().for_each(|l| out.push_str(l));
    folded.then_some(out)
}

/// Go: when exactly one side changed the function's one-line signature, and
/// only its result list, `texts` with that line in all three versions. The
/// other side's edit must not depend on the results: its new lines hold no
/// `return`, no use of the function's own name (a recursive call), and no
/// name the signature gained or lost. Nor may either list name its results:
/// a name that stays can change its type, and with it that of every local
/// computed from it.
fn fold_signature(texts: [&str; 3], alg: line::DiffAlgorithm) -> Option<[String; 3]> {
    let mut sigs = Vec::with_capacity(3);
    for t in texts {
        let lexed = lex(t, Family::Go)?;
        let at = lexed.iter().position(|l| !l.code.is_empty() || l.open)?;
        let l = &lexed[at];
        if l.open || l.stack != b"{" {
            return None;
        }
        let raw = t.split_inclusive('\n').nth(at)?;
        sigs.push((at, raw, l.code.clone()));
    }
    let (changed, other) = match (sigs[1].1 == sigs[0].1, sigs[2].1 == sigs[0].1) {
        (false, true) => (1, 2),
        (true, false) => (2, 1),
        _ => return None,
    };
    let (old, new) = (sigs[0].2.as_str(), sigs[changed].2.as_str());
    let (params, name) = go_params(old)?;
    if go_params(new)?.0 != params
        || names_results(&old[params.len()..])
        || names_results(&new[params.len()..])
    {
        return None;
    }
    let (old_names, new_names): (HashSet<&str>, HashSet<&str>) =
        (idents(old).collect(), idents(new).collect());
    let lexed = lex(texts[other], Family::Go)?;
    for (_, added) in line::diff_ranges(texts[0], texts[other], alg) {
        for l in lexed.get(added)? {
            let returns = tokens(&l.code).any(|w| w == "return");
            let depends = |w: &str| w == name || old_names.contains(w) != new_names.contains(w);
            if returns || idents(&l.code).any(depends) {
                return None;
            }
        }
    }
    let line = sigs[changed].1;
    let with = |v: usize| -> String {
        texts[v]
            .split_inclusive('\n')
            .enumerate()
            .map(|(i, l)| if i == sigs[v].0 { line } else { l })
            .collect()
    };
    Some([with(0), with(1), with(2)])
}

/// Whether the Go result list `results` (what follows the parameters, up to
/// the `{`) names its results: `(v int, err error)`, not `(int, error)`.
fn names_results(results: &str) -> bool {
    let Some(list) = results.trim_start().strip_prefix('(') else {
        return false;
    };
    let mut depth = 0usize;
    let parts = list.split(|c: char| {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        c == ',' && depth == 0
    });
    // `chan int` and `func() error` are types; `v int` is a name and a type.
    parts.map(str::trim).any(|p| {
        let word = first_word(p);
        !matches!(word, "" | "chan" | "func" | "interface" | "struct")
            && p[word.len()..].starts_with(char::is_whitespace)
            && !p[word.len()..].trim_start().starts_with(['{', ')'])
    })
}

/// A Go signature `func (recv) name[T any](params) results {` up to the end
/// of its parameter list, and the function's name.
fn go_params(code: &str) -> Option<(&str, &str)> {
    let start = code.strip_prefix("func")?;
    if !start.starts_with([' ', '(']) {
        return None;
    }
    let mut at = code.len() - start.trim_start().len();
    if code[at..].starts_with('(') {
        at = group_end(code, at)?;
        at = code.len() - code[at..].trim_start().len();
    }
    let len = code[at..].find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    let name = &code[at..at + len];
    if name.is_empty() {
        return None;
    }
    at += len;
    if code[at..].starts_with('[') {
        at = group_end(code, at)?;
    }
    if !code[at..].starts_with('(') {
        return None;
    }
    Some((&code[..group_end(code, at)?], name))
}

/// The position right after the bracket that closes the one at `open`.
fn group_end(code: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in code.bytes().enumerate().skip(open) {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn merge_once(texts: [&str; 3], lang: Language, opts: &line::MergeOptions) -> Option<String> {
    merge_checked(texts, lang, opts, false)
}

/// [`merge_once`]; with `need_condition`, `None` unless a touching pair was
/// an `if` condition and its body.
fn merge_checked(
    texts: [&str; 3],
    lang: Language,
    opts: &line::MergeOptions,
    need_condition: bool,
) -> Option<String> {
    let fam = family_of(lang)?;
    if fam == Family::Ecma && texts.iter().any(|t| has_jsx(t)) {
        return None;
    }
    let mut versions = Vec::with_capacity(3);
    for t in texts {
        versions.push(Version::new(t, fam)?);
    }
    let [b, o, t] = texts;
    let alg = opts.diff_algorithm;
    let side_hunks = |s: &str, side: usize| {
        line::diff_ranges(b, s, alg)
            .into_iter()
            .map(move |(base, new)| Hunk { side, base, new })
    };
    let ours: Vec<Hunk> = side_hunks(o, 1).collect();
    let theirs: Vec<Hunk> = side_hunks(t, 2).collect();
    let text_of = |h: &Hunk, v: usize| &versions[v].lines[h.new.clone()];
    let mut all: Vec<Hunk> = Vec::with_capacity(ours.len() + theirs.len());
    let mut touching: Vec<(usize, usize)> = Vec::new();
    let mut identical: HashSet<usize> = HashSet::new();
    for x in &ours {
        for (yi, y) in theirs.iter().enumerate() {
            if x.base == y.base && text_of(x, 1) == text_of(y, 2) {
                identical.insert(yi);
                continue;
            }
            let (p, q) = if (x.base.start, x.base.end) <= (y.base.start, y.base.end) {
                (x, y)
            } else {
                (y, x)
            };
            if p.base.end > q.base.start || (p.base.is_empty() && p.base == q.base) {
                return None;
            }
        }
    }
    for x in ours {
        let both = theirs
            .iter()
            .enumerate()
            .any(|(yi, y)| identical.contains(&yi) && y.base == x.base);
        all.push(Hunk {
            side: if both { 3 } else { 1 },
            ..x
        });
    }
    for (yi, y) in theirs.into_iter().enumerate() {
        if !identical.contains(&yi) {
            all.push(y);
        }
    }
    all.sort_by_key(|h| (h.base.start, h.base.end));
    for i in 1..all.len() {
        if all[i - 1].base.end == all[i].base.start {
            touching.push((i - 1, i));
        }
    }
    if touching.is_empty() {
        // Nothing touches: the line merge would not have conflicted here.
        return None;
    }
    // 2a. One reading of each side's diff: no hunk of a side deletes a line
    // still in that side or inserts a line already in base. Then the lines
    // the two versions share appear in the same order and number in both,
    // every minimal diff matches them alike, and the hunks are the only
    // ones. Otherwise repeated lines (`x = x + 1`, `}`) may align either
    // way, a hunk may sit somewhere else, and the two sides may have
    // changed one and the same line. Blank lines at the top of a Go hunk are
    // let through here, but then only as part of an `if` header's rewrite.
    let mut blank_led: Vec<usize> = Vec::new();
    for (i, h) in all.iter().enumerate() {
        // An identical hunk (3) has ours' lines; theirs holds the same.
        let side = &versions[if h.side == 2 { 2 } else { 1 }];
        let added = &side.lines[h.new.clone()];
        let blank = match fam {
            Family::Go => added.iter().take_while(|l| l.trim().is_empty()).count(),
            _ => 0,
        };
        let (blank, added) = added.split_at(blank);
        let in_base = |l: &&str| versions[0].lines.contains(l);
        if versions[0].lines[h.base.clone()]
            .iter()
            .any(|l| side.lines.contains(l))
            || added.iter().any(in_base)
        {
            return None;
        }
        if blank.iter().any(in_base) {
            blank_led.push(i);
        }
    }
    let changed = presence_changed(&versions);
    // 5. No interaction, between any two hunks of different sides: one
    // safe touching pair must not carry a dependency further apart.
    for p in all.iter().filter(|h| h.side == 1) {
        for q in all.iter().filter(|h| h.side == 2) {
            independent(p, q, &versions, &changed, fam)?;
        }
    }
    // 6. A header at the end of a hunk takes the next statement as its
    // body, however many comment lines lie between: no touch needed.
    if captures(&all, &versions, fam) {
        return None;
    }
    let mut condition = false;
    for &(pi, qi) in &touching {
        let (p, q) = (&all[pi], &all[qi]);
        if p.side == q.side || p.side == 3 || q.side == 3 {
            return None;
        }
        if blank_led.contains(&qi) {
            return None;
        }
        let blank = blank_led.contains(&pi);
        if blank || apart(p, q, &versions, fam).is_none() {
            condition_and_body(p, q, &all, &versions, fam)?;
            condition = true;
            blank_led.retain(|&i| i != pi);
        }
    }
    if !blank_led.is_empty() {
        return None;
    }
    if need_condition && !condition {
        return None;
    }
    // Apply every hunk to base.
    let mut out = String::with_capacity(o.len().max(t.len()) + 64);
    let mut at = 0;
    for h in &all {
        for l in &versions[0].lines[at..h.base.start] {
            out.push_str(l);
        }
        let v = if h.side == 2 { 2 } else { 1 };
        for l in &versions[v].lines[h.new.clone()] {
            out.push_str(l);
        }
        at = h.base.end;
    }
    for l in &versions[0].lines[at..] {
        out.push_str(l);
    }
    Some(out)
}

/// Check 6 of the module doc: whether a header at the end of some hunk, in
/// base or in its side, governs a statement the other side edits. `all` is
/// sorted by base position.
fn captures(all: &[Hunk], versions: &[Version], fam: Family) -> bool {
    all.iter().enumerate().any(|(i, h)| {
        let v = if h.side == 2 { 2 } else { 1 };
        // In the side: the header the hunk adds, or one above it.
        let side = &versions[v];
        let in_side = side
            .bare_header(h.new.end, fam)
            .map(|p| base_end(all, i, v, side.body_end(p, fam)));
        // In base: a header the hunk drops, rewrites or parts from its body.
        let base = &versions[0];
        let in_base = base
            .bare_header(h.base.end, fam)
            .map(|p| base.body_end(p, fam));
        let Some(end) = in_side.max(in_base) else {
            return false;
        };
        // A hunk both sides made: `merge` retries with it folded into base.
        h.side == 3
            || all
                .iter()
                .any(|q| q.side != h.side && (h.base.end..end).contains(&q.base.start))
    })
}

/// The base position (exclusive end) of position `end` of version `v`, at or
/// after the end of its hunk `all[i]`.
fn base_end(all: &[Hunk], i: usize, v: usize, end: usize) -> usize {
    let last = end.saturating_sub(1);
    let (mut b, mut n) = (all[i].base.end, all[i].new.end);
    // Only the length of a shared hunk's `new` is in `v`'s coordinates.
    for k in all[i + 1..].iter().filter(|k| k.side == v || k.side == 3) {
        let gap = k.base.start.saturating_sub(b);
        if last < n + gap {
            break;
        }
        n += gap;
        if last < n + k.new.len() {
            return k.base.end;
        }
        n += k.new.len();
        b = k.base.end;
    }
    b + last.saturating_sub(n) + 1
}

/// Checks 2 to 4 of the module doc for hunk `p`, ending at the base line
/// where hunk `q` (of the other side) starts.
fn apart(p: &Hunk, q: &Hunk, versions: &[Version], fam: Family) -> Option<()> {
    let at = q.base.start;
    let (base, pv, qv) = (&versions[0], &versions[p.side], &versions[q.side]);
    // 2. No slide: the line before the boundary is the same in base and
    // in p's side (p could move up by one), or the line after it is the
    // same in base and in q's side (q could move down by one).
    let same = |a: Option<&str>, b: Option<&str>| match (a, b) {
        (Some(a), Some(b)) => a.trim() == b.trim(),
        _ => false,
    };
    fn before<'v>(v: &Version<'v>, i: usize) -> Option<&'v str> {
        i.checked_sub(1).and_then(|i| v.lines.get(i).copied())
    }
    fn line<'v>(v: &Version<'v>, i: usize) -> Option<&'v str> {
        v.lines.get(i).copied()
    }
    if same(before(base, at), before(pv, p.new.end)) || same(line(base, at), line(qv, q.new.start))
    {
        return None;
    }
    // 2b. An insertion next to a rewrite: the rewrite's statement next to
    // the insertion must provably be one base statement rewritten in place
    // (see `same_statement`), matched by no other statement of the
    // rewrite. Otherwise the rewrite may be an insertion at the same spot
    // plus a deletion, and the order of the two insertions is a guess.
    for (ins, other, ov) in [(p, q, qv), (q, p, pv)] {
        if ins.base.is_empty() && !other.new.is_empty() && !other.base.is_empty() {
            // `ins` before `other` when it is `p`, after it when it is `q`.
            let first = std::ptr::eq(ins, p);
            anchored(base, &other.base, ov, &other.new, first, fam)?;
        }
    }
    // 3. A statement boundary in all three versions, inside the same
    // brackets. In q's side, p's old lines are unchanged and end at
    // q's start.
    let q_hunk_start = q.new.start.checked_sub(at - p.base.start)?;
    let s0 = base.boundary(at, p.base.start, fam)?;
    let s1 = pv.boundary(p.new.end, p.new.start, fam)?;
    let s2 = qv.boundary(q.new.start, q_hunk_start, fam)?;
    if s0 != s1 || s0 != s2 {
        return None;
    }
    // 4. Whole hunks.
    for (h, v) in [(p, pv), (q, qv)] {
        if !base.balanced(&h.base) || !v.balanced(&h.new) {
            return None;
        }
    }
    Some(())
}

/// The other way check 3 of the module doc accepts a touching pair: hunk `p`
/// rewrites the header of an `if` and hunk `q`, of the other side,
/// edits literals in the lines right after it, inside its block. Every hunk of
/// `q`'s side in `all` is checked: one further down the block, or after it (a
/// guard that returns early), depends on the condition just the same.
fn condition_and_body(
    p: &Hunk,
    q: &Hunk,
    all: &[Hunk],
    versions: &[Version],
    fam: Family,
) -> Option<()> {
    let (base, pv, qv) = (&versions[0], &versions[p.side], &versions[q.side]);
    if q.base.is_empty() || q.new.is_empty() {
        return None;
    }
    let [(r0, old), (r1, new)] = rewritten_header(p, base, pv, fam)?;
    let (h0, h1) = (r0.start, r1.start);
    // The header is unchanged in q's side.
    let kept = q.new.start.checked_sub(r0.len())?..q.new.start;
    if qv.lines.get(kept)? != base.lines.get(r0.clone())? {
        return None;
    }
    if indent_of(base.lines[h0]) != indent_of(pv.lines[h1])
        || base.stack_at(h0)? != pv.stack_at(h1)?
    {
        return None;
    }

    // The same `if` with another condition, not another `if` in its place,
    // and not the same test the other way round (the branches were swapped).
    let names = |v: &Version, r: Range<usize>| -> HashSet<String> {
        let lines = v.lexed[r].iter();
        let all = lines.flat_map(|l| idents(&l.code).chain(idents(&l.interp)));
        all.map(str::to_owned).collect()
    };
    let (old_names, new_names) = (names(base, r0.clone()), names(pv, r1.clone()));
    if old_names.is_disjoint(&new_names) {
        return None;
    }
    const POLARITY: &[&str] = &[
        "!", "=", "<", ">", "&", "|", "(", ")", "not", "is", "and", "or", "true", "false", "True",
        "False",
    ];
    // Sorted: `b < a` is `a < b` compared the other way.
    fn test(code: &str) -> Vec<&str> {
        let kept = tokens(code).filter(|t| !POLARITY.contains(t));
        // `x === null` and `x !== undefined` are one test, too.
        let kept = kept.map(|t| if t == "undefined" { "null" } else { t });
        let mut kept: Vec<&str> = kept.collect();
        kept.sort_unstable();
        kept
    }
    // Equal codes differ only inside a string or a comment: no flip.
    if old != new && test(old) == test(new) {
        return None;
    }
    // Nor the same names with other operators or in another order (`n < 1`
    // and `n > 0`): only a literal may differ then (`n > 1` and `n > 2`).
    fn operands(code: &str) -> Vec<&str> {
        let mut names: Vec<&str> = idents(code).collect();
        names.sort_unstable();
        names
    }
    if operands(old) == operands(new) && !without_literals(old).eq(without_literals(new)) {
        return None;
    }

    let raw_headers = [(base, &r0), (pv, &r1)].map(|(v, r)| {
        let lines = v.lines[r.clone()].iter();
        let mut all: Vec<String> = lines.flat_map(|l| literals(l)).collect();
        all.sort_unstable();
        all
    });
    // A regex is a literal that `literals` doesn't see: `/\.js$/.test(x)`.
    if fam == Family::Ecma && (old.contains('/') || new.contains('/')) {
        return None;
    }
    // Nor one term of it turned round next to new ones. What a template
    // string or f-string reads is in no term.
    let reads = |lines: &[Line]| lines.iter().any(|l| !l.interp.trim().is_empty());
    if old != new
        && (reads(&base.lexed[r0.clone()])
            || reads(&pv.lexed[r1.clone()])
            || flips_a_term(old, new, raw_headers[0] == raw_headers[1], fam))
    {
        return None;
    }

    // Every edit of q's side only changes literals, in lines that use no name
    // the condition binds (at any depth), gains or loses, and no value that
    // it tests.
    fn binds(code: &str) -> HashSet<&str> {
        let targets = assignments(code).flat_map(|(at, _)| idents(&code[..at]));
        targets.collect()
    }
    let (old_bound, new_bound) = (binds(old), binds(new));
    let depends = |w: &String| {
        old_names.contains(w) != new_names.contains(w)
            || old_bound.contains(w.as_str())
            || new_bound.contains(w.as_str())
    };
    let mut tested = paths(base, r0.clone());
    tested.extend(paths(pv, r1.clone()));
    // An empty string is false in TS/JS and Python, but `code` hides which
    // strings are empty: `p.x == ""` may be `p.x` turned round.
    if old != new && raw_headers.iter().flatten().any(|l| l == "\"") {
        return None;
    }
    let compares = old.contains(['<', '>']) || new.contains(['<', '>']);
    for h in all.iter().filter(|h| h.side == q.side) {
        if !value_edit(h, base, qv, fam) {
            return None;
        }
        let mut lines = h.base.clone().zip(h.new.clone());
        if lines.any(|(i, j)| {
            // `nil` and `true` are literals, too: any edit is one here.
            raw_headers[0] != raw_headers[1]
                || coupled_literals(base.lines[i], qv.lines[j], &raw_headers, compares)
                || flips_a_flag(&base.lexed[i].code, &qv.lexed[j].code)
        }) {
            return None;
        }
        for (v, r) in [(base, &h.base), (qv, &h.new)] {
            let guarded = |p: &String| {
                let kin = |t: &String| owner(p).is_some() && owner(p) == owner(t);
                tested.iter().any(|t| same_value(p, t) || kin(t))
            };
            if names(v, r.clone()).iter().any(depends) || paths(v, r.clone()).iter().any(guarded) {
                return None;
            }
        }
    }

    // p's side added, removed or changed no `else` of this `if`, and edits
    // nothing else in it. (q's side can't: its lines hold no block.)
    let (chain, end) = else_chain(base, &r0, fam)?;
    let inside = |h: &Hunk| h.base.end > h0 && h.base.start <= end + 1;
    if all
        .iter()
        .any(|h| h.side != q.side && !std::ptr::eq(h, p) && inside(h))
    {
        return None;
    }
    (else_chain(pv, &r1, fam)?.0 == chain).then_some(())
}

/// The `if` header that hunk `p` rewrites, in base and in p's side: its lines
/// and its code on one line. The hunk ends with the header. In Go it may start
/// with comments and blank lines above the header, or inside the header.
fn rewritten_header<'v>(
    p: &Hunk,
    base: &'v Version,
    pv: &'v Version,
    fam: Family,
) -> Option<[(Range<usize>, &'v str); 2]> {
    if fam != Family::Go {
        let one = |v: &'v Version, r: &Range<usize>| {
            (r.len() == 1).then_some((r.clone(), if_header(v, r.start, fam)?))
        };
        return Some([one(base, &p.base)?, one(pv, &p.new)?]);
    }
    if p.base.is_empty() || p.new.is_empty() {
        return None;
    }
    let ending = |v: &'v Version, r: &Range<usize>| {
        let at = v.headers.binary_search_by_key(&r.end, |(h, _)| h.end);
        let (h, code) = v.headers.get(at.ok()?)?;
        let above = v.lexed.get(r.start..h.start.max(r.start))?;
        let no_code = above.iter().all(|l| l.code.is_empty() && !l.open);
        no_code.then_some((h.clone(), code.as_str()))
    };
    let (old, new) = (ending(base, &p.base)?, ending(pv, &p.new)?);
    // The header's lines above the hunk are the same ones in both.
    let above = |h: &Range<usize>, r: &Range<usize>| r.start.saturating_sub(h.start);
    (above(&old.0, &p.base) == above(&new.0, &p.new)).then_some([old, new])
}

/// The owner of the member path `path` (`c.log` of `c.log.Info`).
fn owner(path: &str) -> Option<&str> {
    path.rsplit_once('.').map(|(owner, _)| owner)
}

/// The string and number literals of a source line, sorted. A string is its
/// text after a `"`, whatever its quotes; one that doesn't close runs to the
/// end of the line. Comments count as code: that only adds literals.
fn literals(raw: &str) -> Vec<String> {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    let mut out = Vec::new();
    let mut chars = raw.trim_end().chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '"' | '\'' | '`') {
            let mut text = String::from('"');
            while let Some(d) = chars.next() {
                if d == c {
                    break;
                }
                text.push(d);
                if d == '\\' {
                    text.extend(chars.next());
                }
            }
            out.push(text);
        } else if word(c) {
            let mut text = String::from(c);
            let number = c.is_ascii_digit();
            while let Some(d) = chars.next_if(|&d| word(d) || (number && d == '.')) {
                text.push(d);
            }
            if number {
                out.push(text);
            }
        }
    }
    out.sort_unstable();
    out
}

/// Whether the edit of source line `old` to `new` changes literals that may
/// belong to the condition: one that one of the `headers` holds, or a number
/// when a header `compares`.
fn coupled_literals(old: &str, new: &str, headers: &[Vec<String>; 2], compares: bool) -> bool {
    let (old, new) = (literals(old), literals(new));
    if old == new {
        return false;
    }
    let count = |list: &[String], l: &String| list.iter().filter(|x| *x == l).count();
    old.iter().chain(&new).any(|l| {
        count(&old, l) != count(&new, l)
            && (headers.iter().any(|h| h.contains(l)) || (compares && !l.starts_with('"')))
    })
}

/// Whether the edit of code line `old` to `new` trades true literals for
/// false ones, or the reverse.
fn flips_a_flag(old: &str, new: &str) -> bool {
    let count = |code: &str, set: [&str; 3]| tokens(code).filter(|t| set.contains(t)).count();
    let trues = |code| count(code, ["true", "True", "1"]);
    let falses = |code| count(code, ["false", "False", "0"]);
    let (t, f) = (trues(old).cmp(&trues(new)), falses(old).cmp(&falses(new)));
    t.is_ne() && t == f.reverse()
}

/// Whether a term of the `if` header `new` may test a value the other way
/// round than a term of `old`. No list of negations is complete, so two terms
/// that read one value pass only when
///
/// - both headers hold both terms, token for token, but for the equivalents
///   of [`canonical`]; or
/// - both are bare calls of different functions that share arguments
///   (`off(id)` and `trip(k, id)`): two tests, not one turned round. A call
///   may set the names the header tests (`v, err := get(id); err != nil`);
///   each of those tests must then be a bare call or value, or in both
///   headers, or in Go the `n != nil` of an `n := c.reg` that reads nothing
///   the other header does. A Go call may have calls and literals of names as
///   arguments, but none that names the other function: `not(off(id))` is
///   `off(id)` turned round.
///
/// `same_literals`: the headers hold the same strings, which terms hide.
fn flips_a_term(old: &str, new: &str, same_literals: bool, fam: Family) -> bool {
    let (Some(old), Some(new)) = (terms(old), terms(new)) else {
        return true;
    };
    let same = |a: &Term, b: &Term| {
        a.init == b.init && a.words == b.words && (same_literals || !a.words.contains(&"\""))
    };
    let within = |a: &Term, list: &[Term]| list.iter().any(|b| same(a, b));
    let apart = |t: &Term, other: &[Term]| !other.iter().any(|o| t.shares_value(o));
    // `n != nil` after `n := c.reg`.
    let found = |t: &Term, list: &[Term], other: &[Term]| {
        let [n, "!", "=", "nil"] = t.words.as_slice() else {
            return false;
        };
        let binds = |i: &Term| {
            matches!(i.words.as_slice(), [m, ":", "=", path @ ..]
                if m == n && is_path(path) && !LITERAL_NAMES.contains(&path[0]))
        };
        fam == Family::Go
            && apart(t, other)
            && list.iter().any(|i| i.init && binds(i) && apart(i, other))
    };
    let settled = |list: &[Term], other: &[Term]| {
        let mut tests = list.iter().filter(|t| !t.init);
        tests.all(|t| {
            within(t, other)
                || is_path(&t.words)
                || callee(&t.words, fam).is_some()
                || found(t, list, other)
        })
    };
    let inits_settled = settled(&old, &new) && settled(&new, &old);
    let two_tests = |a: &Term, b: &Term| {
        let (Some(f), Some(g)) = (a.call(fam), b.call(fam)) else {
            return false;
        };
        let wraps = |t: &Term, outer: &Call, inner: &Call| {
            outer.nested && inner.path.last().is_some_and(|f| t.words.contains(f))
        };
        f.path != g.path
            && !wraps(a, &f, &g)
            && !wraps(b, &g, &f)
            && (inits_settled || !(a.init || b.init))
    };
    old.iter().any(|a| {
        new.iter().any(|b| {
            a.shares_value(b)
                && !same(a, b)
                && !(within(a, &new) && within(b, &old))
                && !two_tests(a, b)
        })
    })
}

/// One operand of the `&&`s and `||`s of a condition, or the statement
/// before a Go condition (`init`).
struct Term<'a> {
    words: Vec<&'a str>,
    paths: HashSet<String>,
    init: bool,
}

impl<'a> Term<'a> {
    fn new(words: &[&'a str], init: bool) -> Self {
        let words = canonical(words);
        let mut paths = paths_in(&words.join(" "));
        // `paths_in` leaves receivers out, but `self is None` tests one.
        let receivers = words
            .iter()
            .filter(|w| matches!(**w, "this" | "self" | "cls"));
        paths.extend(receivers.map(|w| (*w).to_owned()));
        Term { words, paths, init }
    }

    /// Whether both read one value, or a part of it. Constants (`true`)
    /// count as one value.
    fn shares_value(&self, other: &Self) -> bool {
        (self.paths.is_empty() && other.paths.is_empty())
            || self
                .paths
                .iter()
                .any(|a| other.paths.iter().any(|b| same_value(a, b)))
    }

    /// The function a bare call calls; for an `init`, the one whose results
    /// it assigns.
    fn call(&self, fam: Family) -> Option<Call<'_, 'a>> {
        let mut words = self.words.as_slice();
        if self.init {
            words = &words[words.iter().position(|w| *w == "=")? + 1..];
        }
        callee(words, fam)
    }
}

/// The terms of an `if` header, taken out of their parentheses. `None` when
/// it holds an operator that binds weaker than `&&` and `||` and may turn a
/// term round: a conditional expression, `??`, a lambda or a comma.
fn terms(header: &str) -> Option<Vec<Term<'_>>> {
    let code = header.strip_prefix("if")?.trim_end();
    let code = code.strip_suffix(['{', ':']).unwrap_or(code);
    let words: Vec<&str> = tokens(code).collect();
    let conditional = |i: usize| match words[i] {
        "else" | "lambda" => true,
        // Not the `?.` of a member (`a ?.5 : b` is a conditional).
        "?" => {
            words.get(i + 1) != Some(&".")
                || !words
                    .get(i + 2)
                    .is_some_and(|w| !w.starts_with(|c: char| c.is_ascii_digit()))
        }
        "=" => words.get(i + 1) == Some(&">"),
        _ => false,
    };
    if (0..words.len()).any(conditional) {
        return None;
    }
    let mut out = Vec::new();
    let mut rest = words.as_slice();
    if let Some(at) = top_level(rest, |w| w[0] == ";").first() {
        out.push(Term::new(&rest[..*at], true));
        rest = &rest[at + 1..];
    }
    let mut todo = vec![rest];
    while let Some(part) = todo.pop() {
        let part = unwrapped(part);
        if !top_level(part, |w| matches!(w[0], "," | ";")).is_empty() {
            return None;
        }
        let double = |w: &[&str]| matches!(w, ["&", "&", ..] | ["|", "|", ..]);
        let cut = top_level(part, |w| double(w) || matches!(w[0], "and" | "or"));
        match cut.first() {
            Some(&at) => {
                let len = if double(&part[at..]) { 2 } else { 1 };
                todo.push(&part[..at]);
                todo.push(&part[at + len..]);
            }
            None => out.push(Term::new(part, false)),
        }
    }
    Some(out)
}

/// The positions in `words`, outside all brackets, where `found` holds for
/// the words from there on (never empty).
fn top_level(words: &[&str], found: impl Fn(&[&str]) -> bool) -> Vec<usize> {
    let mut depth = 0usize;
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        match *w {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            _ if depth == 0 && found(&words[i..]) => out.push(i),
            _ => {}
        }
    }
    out
}

/// `words` without the parentheses around all of it.
fn unwrapped<'w, 'a>(mut words: &'w [&'a str]) -> &'w [&'a str] {
    while let ["(", inner @ .., ")"] = words {
        // `(a) == (b)`: the first one closes before the end.
        let mut depth = 1usize;
        for w in inner {
            match *w {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return words;
            }
        }
        words = inner;
    }
    words
}

/// The words of a term, with the proven equivalents made equal: `p!.x` (TS)
/// is `p.x`, and `p.x != null` (`undefined`, `is not None`) is the test
/// `p.x`. Not Go's `err != nil`: no Go value is tested both ways.
fn canonical<'a>(words: &[&'a str]) -> Vec<&'a str> {
    let next = |i: usize| words.get(i + 1).copied();
    let kept = words
        .iter()
        .enumerate()
        .filter(|(i, w)| !(**w == "!" && *i > 0 && next(*i) == Some(".")));
    let mut out: Vec<&str> = kept.map(|(_, w)| *w).collect();
    if let [value @ .., "!", "=", "null" | "undefined"] | [value @ .., "is", "not", "None"] =
        out.as_slice()
    {
        if is_path(value) {
            out.truncate(value.len());
        }
    }
    out
}

/// Whether `words` are a name or a member path (`a.b?.c`) and no more.
fn is_path(words: &[&str]) -> bool {
    let mut parts = words.split(|w| *w == ".");
    let last = parts.next_back();
    parts.all(|p| matches!(p, [w] | [w, "?"] if is_name(w)))
        && matches!(last, Some([w]) if is_name(w))
}

/// Names that are literals, in any of the languages.
const LITERAL_NAMES: &[&str] = &[
    "true",
    "false",
    "nil",
    "null",
    "undefined",
    "None",
    "True",
    "False",
];

/// A bare call (see [`callee`]).
struct Call<'w, 'a> {
    /// The function it calls.
    path: &'w [&'a str],
    /// Its arguments are more than names and member paths.
    nested: bool,
}

/// `words` as one bare call, of names only (`c.trip(k, id)`): a literal
/// argument may turn the result round. In Go the arguments may hold calls and
/// composite literals of names, too (`trip(k, Scope{is(c.id())}...)`).
fn callee<'w, 'a>(words: &'w [&'a str], fam: Family) -> Option<Call<'w, 'a>> {
    let open = words.iter().position(|w| *w == "(")?;
    let (path, args) = (&words[..open], words[open + 1..].strip_suffix(&[")"])?);
    let mut each = args.split(|w| *w == ",");
    let plain = |a: &[&str]| is_path(a) && !LITERAL_NAMES.contains(&a[0]);
    let nested = !args.is_empty() && !each.all(plain);
    (is_path(path) && (!nested || (fam == Family::Go && names_only(args))))
        .then_some(Call { path, nested })
}

/// Whether the Go call arguments `args` are made of names alone, in member
/// paths, calls and composite literals. `T{}` is a literal: a zero value.
fn names_only(args: &[&str]) -> bool {
    let mut depth = 0usize;
    let mut prev = "";
    for &w in args {
        let ok = match w {
            "(" | "{" => {
                depth += 1;
                is_name(prev)
            }
            ")" | "}" => {
                // `f(a).g(b)`: the first call closes before the end.
                let Some(less) = depth.checked_sub(1) else {
                    return false;
                };
                depth = less;
                w == ")" || prev != "{"
            }
            "." | "," => true,
            _ => is_name(w) && !is_name(prev) && !LITERAL_NAMES.contains(&w),
        };
        if !ok {
            return false;
        }
        prev = w;
    }
    depth == 0
}

/// Whether hunk `h`, from `base` to its side `v`, only changes literal
/// values: line by line, each a whole statement on its own in both versions,
/// with the same tokens but for the literals and the commas between them.
/// Such a line reads the same names, makes the same calls and is reached and
/// left in the same way as before.
fn value_edit(h: &Hunk, base: &Version, v: &Version, fam: Family) -> bool {
    // Tests, conditional expressions, indexing (`xs[1]` may need another
    // guard than `xs[0]`), assignments, blocks, literals with keys.
    const SIGNS: &[char] = &['&', '|', '?', '[', '{', '}', '=', '<', '>', ':'];
    const WORDS: &[&str] = &[
        "if", "elif", "else", "for", "while", "do", "switch", "select", "case", "default", "match",
        "try", "catch", "except", "finally", "with", "func", "function", "def", "lambda", "class",
        "and", "or", "not", "in", "is",
    ];
    let simple = |v: &Version, i: usize| {
        let (Some(l), Some(stack)) = (v.lexed.get(i), v.stack_at(i)) else {
            return false;
        };
        !l.code.is_empty()
            && !l.open
            && !l.cont
            && l.stack == stack
            && l.min_depth >= stack.len()
            && !l.code.contains(SIGNS)
            && !tokens(&l.code).any(|w| WORDS.contains(&w))
            && v.whole(&(i..i + 1), fam) == (i..i + 1)
    };
    !h.base.is_empty()
        && h.base.len() == h.new.len()
        && h.base.clone().zip(h.new.clone()).all(|(i, j)| {
            simple(base, i)
                && simple(v, j)
                && indent_of(base.lines[i]) == indent_of(v.lines[j])
                && base.lexed[i].interp.trim() == v.lexed[j].interp.trim()
                && without_literals(&base.lexed[i].code).eq(without_literals(&v.lexed[j].code))
        })
}

/// The tokens of `code` but for its literals and commas.
fn without_literals(code: &str) -> impl Iterator<Item = &str> {
    const LITERALS: &[&str] = &[
        ",",
        "\"",
        "true",
        "false",
        "nil",
        "null",
        "undefined",
        "None",
        "True",
        "False",
    ];
    tokens(code).filter(|t| !LITERALS.contains(t) && !t.starts_with(|c: char| c.is_ascii_digit()))
}

/// The variables and members lines `r` of `v` read or write, as paths: the
/// longest run `a.b.c` at each identifier, with `?.` and `!.` read as `.`. A
/// member of anything else (`f().y`) starts a path of its own. Template
/// strings and f-strings included.
fn paths(v: &Version, r: Range<usize>) -> HashSet<String> {
    let lines = v.lexed.get(r).unwrap_or(&[]);
    let mut text = String::new();
    for l in lines {
        text.push_str(&l.code);
        text.push(' ');
    }
    for l in lines {
        text.push(';');
        text.push_str(&l.interp);
    }
    paths_in(&text)
}

/// The paths of `text` (see [`paths`]).
fn paths_in(text: &str) -> HashSet<String> {
    let words: Vec<&str> = tokens(text).collect();
    let name = |i: usize| words.get(i).copied().filter(|w| is_name(w));
    let mut out = HashSet::new();
    let mut i = 0;
    while i < words.len() {
        let first = name(i);
        i += 1;
        let Some(first) = first else { continue };
        let mut path = first.to_owned();
        loop {
            let dot = match words.get(i) {
                Some(&("?" | "!")) => i + 1,
                _ => i,
            };
            let (Some(&"."), Some(member)) = (words.get(dot), name(dot + 1)) else {
                break;
            };
            path.push('.');
            path.push_str(member);
            i = dot + 2;
        }
        if !IGNORED.contains(&path.as_str()) {
            out.insert(path);
        }
    }
    out
}

/// Whether token `t` is an identifier or a keyword.
fn is_name(t: &str) -> bool {
    t.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$')
}

/// Whether paths `a` and `b` are equal or one is a part of the other (`r`
/// and `r.z`, not `r` and `rz`).
fn same_value(a: &str, b: &str) -> bool {
    let part = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|m| m.starts_with('.'));
    a == b || part(a, b) || part(b, a)
}

/// The leading whitespace of a line.
fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// The code of line `i` when it is the whole header of an `if` statement
/// that opens a block, on one line; not an `else if`. TS/JS and Python; for
/// Go see [`Version::go_if_header`].
fn if_header<'v>(v: &'v Version, i: usize, fam: Family) -> Option<&'v str> {
    let before = v.stack_at(i)?;
    let l = v.lexed.get(i)?;
    let rest = l.code.strip_prefix("if")?;
    if !rest.starts_with([' ', '\t', '(']) || l.open || l.cont || l.min_depth < before.len() {
        return None;
    }
    // `else` alone on the line above, or a Python line that goes on here.
    if v.bare_header(i, fam).is_some() || i.checked_sub(1).is_some_and(|p| v.lexed[p].cont) {
        return None;
    }
    if fam == Family::Python {
        return (before.is_empty() && l.stack.is_empty() && l.code.ends_with(':'))
            .then_some(l.code.as_str());
    }
    let opens = l.stack.split_last() == Some((&b'{', before));
    if !opens || !matches!(before.last(), None | Some(b'{')) {
        return None;
    }
    // `if (a) for (..) {` has a `(` that closes before the last `)`.
    let head = l.code.strip_suffix('{')?;
    let open = l.code.len() - rest.trim_start().len();
    let whole =
        l.code[open..].starts_with('(') && group_end(&l.code, open) == Some(head.trim_end().len());
    whole.then_some(l.code.as_str())
}

/// Whether the code `head` of an `if` header, without its last `{`, holds a
/// `{` outside all brackets: that may be a whole block before this one.
fn opens_a_block(head: &str) -> bool {
    let mut depth = 0usize;
    head.bytes().any(|c| {
        match c {
            b'{' if depth == 0 => return true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        false
    })
}

/// The source lines (strings differ there, not in `code`) with the `elif`,
/// `else if` and `else` clauses of the `if` whose header is lines `header`, and the
/// last line of the whole `if` (in Python its last code line), or `None` when
/// its end is not plain to see.
fn else_chain<'v>(
    v: &Version<'v>,
    header: &Range<usize>,
    fam: Family,
) -> Option<(Vec<&'v str>, usize)> {
    let at = header.start;
    let mut out = Vec::new();
    if fam == Family::Python {
        let indent = indent_of(v.lines.get(at)?);
        let mut last = at;
        for i in at + 1..v.lexed.len() {
            let (above, l) = (&v.lexed[i - 1], &v.lexed[i]);
            if above.open || above.cont || !above.stack.is_empty() {
                last = i;
                continue;
            }
            if l.code.is_empty() {
                continue;
            }
            let own = indent_of(v.lines[i]);
            if own.len() > indent.len() && own.starts_with(indent) {
                last = i;
                continue;
            }
            if own != indent {
                return indent.starts_with(own).then_some((out, last));
            }
            if !matches!(first_word(&l.code), "else" | "elif") {
                return Some((out, last));
            }
            if l.open || l.cont || !l.stack.is_empty() || !l.code.ends_with(':') {
                return None;
            }
            out.push(v.lines.get(i)?.trim());
            last = i;
        }
        // The unit may end with the block.
        return v.stack_at(v.lexed.len()).map(|_| (out, last));
    }
    let depth = v.stack_at(at)?.len();
    let mut from = header.end;
    loop {
        let end = (from..v.lexed.len()).find(|&i| v.lexed[i].min_depth <= depth)?;
        let l = &v.lexed[end];
        let (clause, line) = match l.code.strip_prefix('}')?.trim_start() {
            "" if l.open => return None,
            // `else` may lead the next code line.
            "" => {
                let next = (end + 1..v.lexed.len())
                    .find(|&i| !v.lexed[i].code.is_empty() || v.lexed[i].open);
                match next {
                    Some(n) if first_word(&v.lexed[n].code) == "else" => {
                        (v.lexed[n].code.as_str(), n)
                    }
                    _ => return Some((out, end)),
                }
            }
            rest if first_word(rest) == "else" => (rest, end),
            _ => return None,
        };
        let l = &v.lexed[line];
        if l.open || l.stack.len() != depth + 1 || !clause.ends_with('{') {
            return None;
        }
        out.push(v.lines.get(line)?.trim());
        from = line + 1;
    }
}

/// The identifier or keyword `code` starts with, empty when it starts
/// otherwise.
fn first_word(code: &str) -> &str {
    code.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .next()
        .unwrap_or("")
}

/// Check 5 of the module doc for hunks `p` and `q` of different sides.
fn independent(
    p: &Hunk,
    q: &Hunk,
    versions: &[Version],
    changed: &[HashSet<&str>; 3],
    fam: Family,
) -> Option<()> {
    let (base, pv, qv) = (&versions[0], &versions[p.side], &versions[q.side]);
    let touched = |h: &Hunk, v: &Version| -> HashSet<String> {
        let mut w = HashSet::new();
        let old = &base.lexed[h.base.clone()];
        for l in old.iter().chain(&v.lexed[h.new.clone()]) {
            writes(&l.code, &mut w);
        }
        let mut out: HashSet<String> = w.into_iter().map(str::to_owned).collect();
        base.targets(&h.base, fam, &mut out);
        v.targets(&h.new, fam, &mut out);
        out.extend(changed[h.side].iter().map(|s| (*s).to_owned()));
        out
    };
    let uses = |h: &Hunk, v: &Version| -> HashSet<String> {
        // Whole statements: a rewritten one may read a name on a line it
        // kept.
        v.lexed[v.whole(&h.new, fam)]
            .iter()
            .flat_map(|l| idents(&l.code).chain(idents(&l.interp)))
            .map(str::to_owned)
            .collect()
    };
    (touched(p, pv).is_disjoint(&uses(q, qv)) && touched(q, qv).is_disjoint(&uses(p, pv)))
        .then_some(())
}

/// Check 2b for a rewrite of base lines `old` (in `base`) into lines `new`
/// (in `side`) with an insertion of the other side right before it
/// (`first`) or right after it: both ranges split into whole statements,
/// the statement next to the insertion is the same statement before and
/// after (`same_statement`), and no other statement of either range
/// matches it, so no reading of the diff puts a different statement there.
fn anchored(
    base: &Version,
    old: &Range<usize>,
    side: &Version,
    new: &Range<usize>,
    first: bool,
    fam: Family,
) -> Option<()> {
    let olds = base.split(old, fam)?;
    let news = side.split(new, fam)?;
    let pick = |v: &Vec<Range<usize>>| if first { v.first() } else { v.last() }.cloned();
    let (a, b) = (pick(&olds)?, pick(&news)?);
    let same = |x: &Range<usize>, y: &Range<usize>| same_statement(base, x, side, y);
    let matches_b = olds.iter().filter(|x| same(x, &b)).count();
    let matches_a = news.iter().filter(|y| same(&a, y)).count();
    (same(&a, &b) && matches_a == 1 && matches_b == 1).then_some(())
}

/// Whether statement `x` of `vx` and statement `y` of `vy` are one
/// statement rewritten in place: same indentation, and either the same
/// target or callee (`key`), or the same tokens but for one identifier
/// (a renamed callee or target), with an identifier in common.
fn same_statement(vx: &Version, x: &Range<usize>, vy: &Version, y: &Range<usize>) -> bool {
    let first_code =
        |v: &Version, r: &Range<usize>| r.clone().find(|&i| !v.lexed[i].code.is_empty());
    let (Some(i), Some(j)) = (first_code(vx, x), first_code(vy, y)) else {
        return false;
    };
    let indent = |l: &str| l.len() - l.trim_start().len();
    if indent(vx.lines[i]) != indent(vy.lines[j]) {
        return false;
    }
    let (kx, ky) = (key(&vx.lexed[i].code), key(&vy.lexed[j].code));
    if kx.is_some() && kx == ky {
        return true;
    }
    fn raw<'a>(v: &Version<'a>, r: &Range<usize>) -> Vec<&'a str> {
        v.lines[r.clone()].iter().flat_map(|l| tokens(l)).collect()
    }
    one_identifier_apart(&raw(vx, x), &raw(vy, y))
}

/// What identifies a statement across a rewrite: its `head` without a
/// declaration keyword (`const`, `let`, `var`, `export`, `await`) and
/// without a compound operator (`x +=` is `x`); just the keyword for a
/// `return` or `throw`. `None` when nothing is left.
fn key(code: &str) -> Option<String> {
    const DROP: &[&str] = &["const", "let", "var", "export", "await"];
    let word = code
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .next()
        .unwrap_or("");
    if word == "return" || word == "throw" {
        return Some(word.to_owned());
    }
    let h =
        head(code).trim_end_matches(|c: char| "+-*/%&|^<>?!~.".contains(c) || c.is_whitespace());
    let mut words = h.split_whitespace().peekable();
    while words.peek().is_some_and(|w| DROP.contains(w)) {
        words.next();
    }
    let k = words.collect::<Vec<_>>().join(" ");
    (!k.is_empty()).then_some(k)
}

/// The tokens of a source line: identifier or number runs, and each other
/// non-space character alone.
fn tokens(line: &str) -> impl Iterator<Item = &str> {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut rest = line;
    std::iter::from_fn(move || {
        rest = rest.trim_start();
        let c = rest.chars().next()?;
        let len = if word(c) {
            rest.find(|c: char| !word(c)).unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        let (t, r) = rest.split_at(len);
        rest = r;
        Some(t)
    })
}

/// Token lists equal but for one position, where both hold an identifier,
/// with an identifier (not a keyword) in common elsewhere.
fn one_identifier_apart(a: &[&str], b: &[&str]) -> bool {
    let ident = |t: &str| {
        t.chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
    };
    if a.len() != b.len() {
        return false;
    }
    let mut diffs = a.iter().zip(b).filter(|(x, y)| x != y);
    let Some((x, y)) = diffs.next() else {
        return false;
    };
    if diffs.next().is_some() || !ident(x) || !ident(y) {
        return false;
    }
    a.iter()
        .zip(b)
        .any(|(s, t)| s == t && ident(s) && !IGNORED.contains(s))
}

/// Per side (index 1 ours, 2 theirs), the identifiers that occur in its
/// unit but not in base's, or in base's but not in its: names it introduced
/// or renamed away.
fn presence_changed<'a>(versions: &'a [Version]) -> [HashSet<&'a str>; 3] {
    let set = |v: &'a Version| -> HashSet<&'a str> {
        v.lexed.iter().flat_map(|l| idents(&l.code)).collect()
    };
    let base = set(&versions[0]);
    let diff = |i: usize| -> HashSet<&'a str> {
        let s = set(&versions[i]);
        s.symmetric_difference(&base).copied().collect()
    };
    [HashSet::new(), diff(1), diff(2)]
}

/// Whether a TS/JS unit holds a line that looks like JSX (`<div`, `</`,
/// `<>`): text between tags is not code this lexer understands.
fn has_jsx(text: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim_start().as_bytes();
        l.first() == Some(&b'<')
            && l.get(1)
                .is_some_and(|&c| c.is_ascii_alphabetic() || c == b'/' || c == b'>')
    })
}

#[cfg(test)]
#[path = "statements_tests.rs"]
mod tests;

/// Shrunk false clean merges found while writing
/// `tests/property_statements.rs` (bead yonk-3uas).
#[cfg(test)]
mod property_regressions {
    use super::*;

    fn refuses(lang: Language, base: &str, ours: &str, theirs: &str) {
        let opts = line::MergeOptions::default();
        assert_eq!(merge([base, ours, theirs], lang, &opts), None, "{lang:?}");
        assert_eq!(merge([base, theirs, ours], lang, &opts), None, "{lang:?}");
    }

    #[test]
    fn sees_a_target_outside_the_hunk() {
        for (lang, base) in [
            (
                Language::TypeScript,
                "function f() {\n  const x =\n    a + 1;\n  use(y);\n}\n",
            ),
            (Language::Go, "func f() {\n\tx :=\n\t\ta + 1\n\tuse(y)\n}\n"),
            (
                Language::Python,
                "def f():\n    x = \\\n        a + 1\n    use(y)\n",
            ),
        ] {
            let ours = base.replace("a + 1", "a + 2");
            refuses(lang, base, &ours, &base.replace("use(y)", "use(x)"));
        }
    }

    #[test]
    fn sees_a_destructured_target_over_several_lines() {
        // `a` is elsewhere in the unit, so no name appears or vanishes.
        let base = "function f() {\n  log(a);\n  keep();\n  go();\n  use(y);\n}\n";
        let ours = base.replace("  go();\n", "  go();\n  ({\n    a,\n  } = src);\n");
        let theirs = base.replace("use(y)", "use(a)");
        refuses(Language::TypeScript, base, &ours, &theirs);
    }

    #[test]
    fn sees_every_chained_target() {
        let base = "def f():\n    log(a, b)\n    keep()\n    go(1)\n    use(y)\n";
        let theirs = base.replace("use(y)", "use(b)");
        for new in ["a = b = 2", "a = 1; b = 2"] {
            let ours = base.replace("go(1)", new);
            refuses(Language::Python, base, &ours, &theirs);
        }
    }

    #[test]
    fn sees_reads_inside_interpolated_strings() {
        for (lang, base, read) in [
            (
                Language::TypeScript,
                "function f() {\n  x = one;\n  use(y);\n}\n",
                "use(`n ${x}`)",
            ),
            (
                Language::Python,
                "def f():\n    x = one\n    use(y)\n",
                "use(rf\"n {x}\")",
            ),
        ] {
            let ours = base.replace("= one", "= two");
            refuses(lang, base, &ours, &base.replace("use(y)", read));
        }
    }

    #[test]
    fn sees_a_dependency_between_hunks_that_do_not_touch() {
        let base = "function f() {\n  x = one;\n  keep();\n  a();\n  b();\n}\n";
        let ours = base.replace("x = one", "x = two").replace("a();", "a(1);");
        let theirs = base.replace("b();", "b(x);");
        refuses(Language::TypeScript, base, &ours, &theirs);
    }

    const COMMENTED: &str =
        "function f(x, y) {\n  a();\n  // note\n  target();\n  k2();\n  b();\n  c();\n}\n";

    fn edit(text: &str, from: &str, to: &str) -> String {
        assert!(text.contains(from), "{from:?} not in {text}");
        text.replacen(from, to, 1)
    }

    /// Bead yonk-lhvf: a braceless header above a comment captures what
    /// the other side puts or changes below it.
    #[test]
    fn a_bare_header_captures_the_next_statement() {
        let ours = edit(COMMENTED, "a();\n", "a();\n  if (x)\n");
        let ours = edit(&ours, "b();", "b(9);");
        let theirs = edit(COMMENTED, "c();", "c(3);");
        for (from, to) in [
            ("// note\n", "// note\n  ins();\n"),
            ("target();", "target(7);"),
            ("  target();\n", ""),
        ] {
            for lang in [Language::TypeScript, Language::JavaScript] {
                refuses(lang, COMMENTED, &ours, &edit(&theirs, from, to));
            }
        }
    }

    #[test]
    fn sees_every_bare_header() {
        let theirs = edit(COMMENTED, "c();", "c(3);");
        let theirs = edit(&theirs, "target();", "target(7);");
        for header in [
            "while (x)",
            "for (; x; )",
            "for await (const v of x)",
            "else",
            "do",
            "if (x &&\n    y(x))",
            "if (x) // why",
            "if (x)\n  /* a block */",
            "if (x)\n",
            "if (x) if (y)",
        ] {
            let ours = edit(COMMENTED, "a();\n", &format!("a();\n  {header}\n"));
            let ours = edit(&ours, "b();", "b(9);");
            refuses(Language::TypeScript, COMMENTED, &ours, &theirs);
        }
    }

    #[test]
    fn sees_a_bare_header_of_base() {
        let base = edit(COMMENTED, "a();\n", "a();\n  if (x)\n");
        let theirs = edit(&base, "c();", "c(3);");
        let theirs = edit(&theirs, "target();", "target(7);");
        for (from, to) in [
            ("  if (x)\n", ""),
            ("if (x)", "if (y)"),
            ("if (x)\n", "if (x)\n  ins();\n"),
            ("// note\n", "// note\n  ins();\n"),
        ] {
            let ours = edit(&edit(&base, "b();", "b(9);"), from, to);
            refuses(Language::TypeScript, &base, &ours, &theirs);
        }
    }

    #[test]
    fn sees_a_bare_header_both_sides_add() {
        let base = edit(COMMENTED, "// note\n", "// note\n  // more\n");
        let both = edit(&base, "a();\n", "a();\n  if (x)\n");
        let ours = edit(&both, "// note\n", "// note\n  ins();\n");
        let ours = edit(&ours, "b();", "b(9);");
        let theirs = edit(&both, "c();", "c(3);");
        let theirs = edit(&theirs, "target();", "target(7);");
        refuses(Language::TypeScript, &base, &ours, &theirs);
    }

    #[test]
    fn merges_edits_a_bare_header_does_not_reach() {
        let opts = line::MergeOptions::default();
        let header = edit(COMMENTED, "a();\n", "a();\n  if (x)\n");
        let header = edit(&header, "b();", "b(9);");
        let c = edit(COMMENTED, "c();", "c(3);");
        let both = edit(&header, "c();", "c(3);");
        for (theirs, want) in [
            (c.clone(), both.clone()),
            (
                edit(&c, "target();\n", "target();\n  ins();\n"),
                edit(&both, "target();\n", "target();\n  ins();\n"),
            ),
            (edit(&c, "a();", "a(1);"), edit(&both, "a();", "a(1);")),
        ] {
            for texts in [[COMMENTED, &header, &theirs], [COMMENTED, &theirs, &header]] {
                let got = merge(texts, Language::TypeScript, &opts);
                assert_eq!(got.as_deref(), Some(want.as_str()));
            }
        }
    }
}
