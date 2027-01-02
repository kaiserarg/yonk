//! tree-sitter parsing into entities. Owned by `swarm/seed/020-tree-sitter-entities.md`.
//!
//! [`parse_entities`] turns one source file into an ordered list of
//! [`Entity`] values that tile the file exactly: concatenating every span
//! reproduces the source byte for byte. Named entities are functions, classes,
//! methods, types, constants, import blocks and top-level statements with a
//! stable key ([`EntityKind::Statement`]: `exports.version = ...` keyed by its
//! target, `describe('x', ...)` by callee and first string argument; a key
//! that repeats in the file makes no entity, nor does a call keyed by its
//! callee alone, such as `app.use(logger)`: only the merge's own parse,
//! `parse_for_merge`, keeps those, numbered by order). Everything else (comments that
//! annotate nothing, blank lines, unkeyed statements, closing braces) becomes
//! an [`EntityKind::Interstitial`].
//!
//! Classes are split into members so that two agents adding or editing
//! different members of one class don't conflict: a class yields a `Class`
//! entity for its header (everything up to the first member), one `Method`
//! entity per member named `Class.member`, and interstitials for the rest
//! (other statements, the closing brace). Members are methods, fields (TS/JS
//! class properties, Python class attributes) and, in Python, nested classes.
//! A nested class is split the same way: a header entity `Outer.Inner` and
//! one entity per member, `Outer.Inner.m`. Fields and nested classes use the
//! `Method` kind too, because the merge engine keys class membership off it
//! (the scope of a member is its name up to the last `.`).
//!
//! Functions and classes nested in a top-level compound statement (Python
//! `if` / `elif` / `else`, `try` / `except` / `else` / `finally`, `with`,
//! `for` / `while` (and their `else`); TS/JS `if` / `else`, `try` / `catch` /
//! `finally`, bare `{ ... }` blocks and module wrappers such as
//! `(function () { ... })();`) are entities too, named after their
//! block with `BLOCK_SEP`: `if TYPE_CHECKING/foo`,
//! `try/except ImportError/foo`, `for n in NAMES/foo`, `{}/foo`,
//! `(function ()/foo`. In TS/JS
//! blocks, types are too, so `declare global { interface Window {} }` yields
//! `declare global/Window`. Wrapping a function in such a block is then
//! a rename of the same function, not a delete and an add. The block's own
//! lines (its header, `else:`, the closing brace) stay interstitials.
//!
//! # Language packs
//!
//! Each language is a `LanguagePack` in its own file (`parse/<lang>.rs`),
//! registered with one line in the `language_packs!` list below. Core merge
//! code never names a language: it asks the pack. See
//! `docs/LANGUAGE_PACKS.md` for how to add one.

/// Declare the pack modules and collect their `PACKS` into [`MODULES`].
macro_rules! language_packs {
    ($( $(#[$attr:meta])* $module:ident ),+ $(,)?) => {
        $( $(#[$attr])* mod $module; )+

        /// Every pack module's `PACKS`, in registration order.
        const MODULES: &[&[&dyn LanguagePack]] = &[ $( $(#[$attr])* $module::PACKS, )+ ];
    };
}

// The registry: one line per pack file. Each file exports
// `pub(super) const PACKS: &[&dyn LanguagePack]`. Keep it sorted so parallel
// additions land on different lines.
language_packs! {
    #[cfg(feature = "csharp")]
    csharp,
    ecma,
    go,
    java,
    python,
    rust,
    #[cfg(test)]
    toy,
}

mod computed_name;
mod escaped_adds;
mod import_type;
mod jsx_text;
mod kept;
mod member_spelling;

#[cfg(test)]
pub(crate) mod conformance;
#[cfg(test)]
mod tests;

use crate::{Entity, EntityKind, Language};
pub(crate) use computed_name::{
    bare, canonical_name, computed_expression, expression_key, known_name, literal_key, unescape,
};
pub(crate) use ecma::{
    rival_enum, rival_enums, rival_types, types_kept_whole, unindented, KeepWhole,
};
pub(crate) use escaped_adds::{beside_changed, only_spellings};
pub(crate) use import_type::is_import;
pub(crate) use kept::Kept;
pub use kept::{reuse_trees, reuse_trees_until_exit, trees_reused};
pub(crate) use member_spelling::written_key;
pub use member_spelling::{
    canonical, is_ecma, last_part, member_key, member_keys, member_patterns, names_key, same_name,
    shown_member, shown_name, split_member, type_constructor_key,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tree_sitter::{Node, Parser, Tree};

/// Everything Yonk needs to know about one language to merge it entity by
/// entity. Implement it in `parse/<lang>.rs` and register the file in
/// `language_packs!`; nothing else in core changes.
pub(crate) trait LanguagePack: Sync {
    /// Stable lower-case id, unique across packs (`"typescript"`). It is the
    /// [`Language::name`] and the language key in the stats file.
    fn name(&self) -> &'static str;

    /// Lower-case file extensions without the dot (`&["ts", "mts"]`). No two
    /// packs may claim the same extension.
    fn extensions(&self) -> &'static [&'static str];

    /// File names (no directory) this language is detected by even
    /// without a known extension (`&["BUILD", "Dockerfile"]`). Matched
    /// case-sensitively and before [`extensions`](Self::extensions), so a
    /// listed name wins over its extension (`BUILD.bazel`). An entry may
    /// hold one `*` standing for one or more characters (`Dockerfile.*`,
    /// `*.Dockerfile`); exact names are tried before such globs, across all
    /// packs. No two packs may claim the same entry. Defaults to none.
    fn filenames(&self) -> &'static [&'static str] {
        &[]
    }

    /// The tree-sitter grammar the source is parsed with.
    fn grammar(&self) -> tree_sitter::Language;

    /// A language to retry with when [`grammar`](Self::grammar) reports a
    /// syntax error (TypeScript retries as TSX for JSX in `.ts` files). Only
    /// one retry is made: the fallback's own fallback is ignored. Its
    /// [`collect`](Self::collect) runs on the retried tree.
    fn fallback(&self) -> Option<Language> {
        None
    }

    /// Whether the grammar only ends a top-level declaration at a newline,
    /// so a valid file whose last line has none is a syntax error to it
    /// (tree-sitter-go, for `type`, `const` and `var`). Such a source is
    /// parsed as if it ended with one; the tree still fits the source.
    fn needs_final_newline(&self) -> bool {
        false
    }

    /// Whether the tree rooted at `root` has a syntax error that the grammar
    /// let pass, so [`Node::has_error`] is false (tree-sitter-python takes a
    /// `def` without a body). Asked of whole files only, by [`missed_error`]:
    /// a single unit, such as a class header without its members, may look
    /// the same. Defaults to none.
    fn missed_error(&self, root: Node) -> bool {
        let _ = root;
        false
    }

    /// The entity queries: push one [`Item`] per named top-level entity of
    /// the error-free tree rooted at `root`. Gaps become interstitials during
    /// tiling, so items need not cover the file, but they must not overlap.
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>);

    /// Whether methods nest inside a class entity (TS/JS, Python) rather
    /// than standing at top level (Go). The merge engine keys class
    /// membership off it.
    fn nests_members(&self) -> bool {
        true
    }

    /// Whether the members of a member (`C.f.E::A` under `C.f`) keep their
    /// order: true for a Rust method split into its match's arms, so the
    /// merge falls back when a side moves two of them past each other.
    /// Java's nested types (`Outer.Inner.m`) are classes, whose members may
    /// move like a top-level class's.
    fn orders_deep_members(&self) -> bool {
        true
    }

    /// Identity heuristic: names a scope may define more than once without
    /// that being a duplicate (Go's `init` and `_`). The semantic checks
    /// skip them.
    fn may_repeat(&self, name: &str) -> bool {
        let _ = name;
        false
    }

    /// The key of the top-level statement `stmt` when it is a call with one
    /// of its own, its callee and first string (`app.get('/users')`, see
    /// [`EntityKind::Statement`]). Calls keyed by their callee alone
    /// ([`CALLEE_GROUP`]) have none. Defaults to none.
    fn call_key(&self, stmt: Node, src: &str) -> Option<String> {
        let _ = (stmt, src);
        None
    }

    /// Safety net for flat containers the merge engine can't see (Go's
    /// `const ( ... )` groups, whose specs are top-level entities between
    /// an opener and a closer entity): whether any entity sits in a
    /// different container in two of `versions` (base, ours, theirs and the
    /// merged result, as entity lists). The merge falls back to lines then,
    /// so a spec never silently changes, say, from `const` to `var`.
    fn container_changed(&self, versions: &[&[Entity]]) -> bool {
        let _ = versions;
        false
    }

    /// Whether a clean merge of `versions` (base, ours, theirs and the merged
    /// result, each with its text) holds code twice, or lost it, that a side
    /// carried from one entity into another (C#: between a type and the
    /// top-level statements). The merge falls back to lines then.
    fn carried_wrongly(&self, versions: [(&[Entity], &str); 4]) -> bool {
        let _ = versions;
        false
    }

    /// Whether a container takes another form in one of the inputs
    /// `versions` (base, ours, theirs) than in another, so their units
    /// can't pair: a TS/JS test suite split into its cases in one version
    /// and kept as one statement in another (a duplicate case name). The
    /// merge then leaves the file to the line merge before merging
    /// entities, as a conflicted entity merge would be worse than git's.
    fn form_changed(&self, versions: &[&[Entity]]) -> bool {
        let _ = versions;
        false
    }

    /// Units the merge must conflict, as (ours' entity names, theirs'
    /// entity names), given `versions` (base, ours, theirs): code both
    /// sides added at one place that likely clashes though its names
    /// differ, say TS/JS test cases pinning rival behaviour. The rest of
    /// the file merges as usual. Both empty by default; `None` when such
    /// code can't be pinned to units, so the line merge decides.
    fn rival_adds(&self, versions: &[&[Entity]]) -> Option<[Vec<String>; 2]> {
        let _ = versions;
        Some([Vec::new(), Vec::new()])
    }

    /// Display only: a finer label than the [`EntityKind`] for an entity of
    /// `kind` whose source text (its span, leading comments included) is
    /// `text`, as `outline` and `find` show it. TypeScript reuses
    /// [`EntityKind::Class`] for a split interface or enum, so the class
    /// member merge applies unchanged, and labels it `interface` or `enum`
    /// here. `None` keeps the kind's own label. Never consulted by the merge.
    fn container_label(&self, kind: EntityKind, text: &str) -> Option<&'static str> {
        let _ = (kind, text);
        None
    }

    /// Display only: a label for a member whose source text is `text`,
    /// nested in a container that `outline` labels `container` (its
    /// [`LanguagePack::container_label`] or its kind's own label). TypeScript
    /// keys interface and enum members as [`EntityKind::Method`] and labels
    /// them `field`, `method` or `member` here. `None` keeps the member
    /// kind's own label. Never consulted by the merge.
    fn member_label(&self, container: &str, text: &str) -> Option<&'static str> {
        let _ = (container, text);
        None
    }

    /// Display only: how `outline`, `find` and `show` print the name of an
    /// entity keyed `name` and labelled `label` (its
    /// [`LanguagePack::container_label`], [`LanguagePack::member_label`] or
    /// kind's own label), when it differs from the key. Statement keys escape
    /// `%` and `#` (`%25`, `%23`), and TS/JS test suites and cases also `.`
    /// and `/`; this undoes it (see [`unescape_key`]). `None`
    /// keeps the key. Never consulted by the merge.
    fn display_name(&self, label: &str, name: &str) -> Option<String> {
        if label == "stmt" && name.contains('%') {
            return Some(unescape_key(name));
        }
        None
    }

    /// Entity-matching tuning for this language (rename threshold). Override
    /// when the default suits the language badly, e.g. a terse language
    /// whose short bodies make renames look alike. Stay within
    /// `0.0 < rename_threshold <= 1.0`; the registry tests check it.
    fn match_options(&self) -> crate::matching::MatchOptions {
        crate::matching::MatchOptions::default()
    }

    /// Body normalisation for rename matching: return `body` with whatever
    /// should not count toward similarity removed (e.g. comment-only lines).
    /// It only scores rename candidates; change classification and merged
    /// output always use the real text, so it can never hide an edit. A
    /// result that is blank is ignored. Defaults to the body unchanged.
    fn normalize_body<'a>(&self, body: &'a str) -> std::borrow::Cow<'a, str> {
        std::borrow::Cow::Borrowed(body)
    }

    /// Node kinds that are identifiers, counted by the semantic checks to
    /// see which names a change references.
    fn is_identifier(&self, kind: &str) -> bool {
        matches!(
            kind,
            "identifier"
                | "property_identifier"
                | "field_identifier"
                | "type_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
                | "private_property_identifier"
        )
    }
}

/// Every registered pack, in registration order.
pub(crate) fn packs() -> impl Iterator<Item = &'static dyn LanguagePack> {
    MODULES.iter().flat_map(|m| m.iter().copied())
}

/// The pack that claims `file_name` (no directory) through
/// [`LanguagePack::filenames`]: an exact entry first, then a one-`*` glob,
/// in registration order.
pub(crate) fn pack_for_file_name(file_name: &str) -> Option<&'static dyn LanguagePack> {
    packs()
        .find(|p| p.filenames().contains(&file_name))
        .or_else(|| {
            packs().find(|p| {
                p.filenames()
                    .iter()
                    .any(|pat| pat.contains('*') && file_name_glob_matches(pat, file_name))
            })
        })
}

/// Whether `name` matches `pattern`, whose single `*` stands for one or
/// more characters. A pattern without `*`, or with more than one, never
/// matches here (exact names are compared directly).
pub(crate) fn file_name_glob_matches(pattern: &str, name: &str) -> bool {
    let Some((prefix, suffix)) = pattern.split_once('*') else {
        return false;
    };
    !suffix.contains('*')
        && name.len() > prefix.len() + suffix.len()
        && name.starts_with(prefix)
        && name.ends_with(suffix)
}

/// The registered pack for `lang` and its grammar slot.
fn grammar_for(lang: Language) -> Option<Grammar> {
    packs()
        .enumerate()
        .find(|(_, p)| p.name() == lang.name())
        .map(|(slot, pack)| Grammar { slot, pack })
}

/// The pack registered for `lang`, if any.
pub(crate) fn pack(lang: Language) -> Option<&'static dyn LanguagePack> {
    grammar_for(lang).map(|g| g.pack)
}

/// Why a file could not be split into entities. Callers fall back to a
/// line-level merge on any of these.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// The tree-sitter grammar could not be loaded (ABI mismatch), or no
    /// pack is registered for the language.
    #[error("could not load the tree-sitter grammar for {0:?}")]
    Grammar(Language),
    /// tree-sitter gave up without producing a tree.
    #[error("tree-sitter produced no tree for {0:?} source")]
    NoTree(Language),
    /// The source has a syntax error; entity boundaries can't be trusted.
    #[error("syntax error in {lang:?} source at byte {offset}")]
    Syntax { lang: Language, offset: usize },
    /// The parse ran over its work or time budget (tree-sitter's error
    /// recovery can blow up on some garbage inputs) and was cancelled.
    #[error("tree-sitter parse of {0:?} source cancelled: over its work or time budget")]
    Cancelled(Language),
    /// Not parsed, or its parse stopped early, because another version of
    /// the same merge failed to parse first: the merge falls back to lines
    /// anyway (bead yonk-hnf5). That other version's error says why.
    #[error("{0:?} source not parsed: another version of the merge failed to parse")]
    Skipped(Language),
}

/// Split `src` into top-level entities that tile it exactly.
///
/// Returns [`ParseError::Syntax`] if tree-sitter reports any error or missing
/// node (after the pack's `fallback`, if any), so
/// the caller can fall back to a line merge.
pub fn parse_entities(lang: Language, src: &str) -> Result<Vec<Entity>, ParseError> {
    parse_with_tree(lang, src).map(|parsed| parsed.entities)
}

/// Below this many bytes in all, [`parse_entities_many`] parses on the
/// calling thread. A thread start (and its parser setup) costs about as much
/// as parsing a few hundred bytes on an idle machine, but on a busy one
/// (agents merge while builds run) a helper can wait milliseconds for a
/// core: the speed budget's small merges (three versions of about 2 KiB)
/// ran up to 1.8x slower threaded than serial there, so they stay serial
/// (bead yonk-slg.69). Same cut-off as the semantic checks' parallel parse.
pub const PARALLEL_MIN_BYTES: usize = 16 * 1024;

/// Stack size of the helper threads [`parse_entities_many`] starts: the
/// usual main-thread size, so deep syntax trees fare no worse on a helper
/// than on the calling thread.
const HELPER_STACK_BYTES: usize = 8 * 1024 * 1024;

/// [`parse_entities`] on every source in `srcs`, in order, with the same
/// results. Several versions of one file (a merge's base, ours and theirs)
/// are parsed at the same time on helper threads when they are big enough
/// to repay a thread, the machine has more than one core and its load
/// average is below [`MAX_LOAD_PER_CORE`] per core: tree-sitter
/// parsing is nearly all of a merge's cost, so this cuts its wall time by
/// up to the number of sources.
///
/// The first source is parsed on the calling thread, with its cached
/// parser. If a helper cannot be started, its source is parsed on the
/// calling thread too. If a helper panics, its source gets a
/// [`ParseError::NoTree`], so the caller falls back to a line merge instead
/// of crashing.
pub fn parse_entities_many<const N: usize>(
    lang: Language,
    srcs: [&str; N],
) -> [Result<Vec<Entity>, ParseError>; N] {
    parse_many(lang, srcs, parse_entities, false)
}

/// [`parse_with_tree`] on every source in `srcs`, in order, threaded like
/// [`parse_entities_many`] (the merge uses [`parse_for_merge_many`]).
pub(crate) fn parse_with_tree_many<const N: usize>(
    lang: Language,
    srcs: [&str; N],
) -> [Result<Parsed, ParseError>; N] {
    parse_many(lang, srcs, parse_with_tree, false)
}

/// Parse `srcs`, whose trees are needed soon one after the other, at once: on
/// helper threads like [`parse_entities_many`]. Does nothing where trees are not
/// kept ([`reuse_trees`]).
pub(crate) fn parse_ahead<const N: usize>(lang: Language, srcs: [&str; N]) {
    if Kept::here().is_on() {
        // A text that doesn't parse is parsed again when it is asked for.
        drop(parse_many(lang, srcs, parse_tree, false));
    }
}

/// `parse` on every source in `srcs`, on helper threads when they are big
/// enough (see [`parse_entities_many`]).
///
/// With `stop_on_error` (the merge, which needs every version, bead
/// yonk-hnf5), the first source that fails stops the rest: a source not yet
/// started is skipped, and a parse running on another thread is cancelled
/// at its next progress tick ([`ABORT`]). Each source stopped that way gets
/// [`ParseError::Skipped`]. So a garbage input that runs a parse to its
/// limits costs one bounded parse, not three.
fn parse_many<T: Send, const N: usize>(
    lang: Language,
    srcs: [&str; N],
    parse: fn(Language, &str) -> Result<T, ParseError>,
    stop_on_error: bool,
) -> [Result<T, ParseError>; N] {
    let stop = stop_on_error.then(|| Arc::new(AtomicBool::new(false)));
    // Helper threads inherit the caller's test-only clock override.
    #[cfg(test)]
    let no_clock = NO_PARSE_CLOCK.with(std::cell::Cell::get);
    let one = |s: &str| -> Result<T, ParseError> {
        #[cfg(test)]
        NO_PARSE_CLOCK.with(|c| c.set(no_clock));
        let Some(stop) = &stop else {
            return parse(lang, s);
        };
        if stop.load(Ordering::Relaxed) {
            return Err(ParseError::Skipped(lang));
        }
        match with_abort(stop, || parse(lang, s)) {
            // Stopped because another source failed.
            Err(ParseError::Cancelled(_)) if stop.load(Ordering::Relaxed) => {
                Err(ParseError::Skipped(lang))
            }
            Err(e) => {
                stop.store(true, Ordering::Relaxed);
                Err(e)
            }
            ok => ok,
        }
    };
    if N < 2 || !threaded(srcs.iter().map(|s| s.len()).sum()) {
        return srcs.map(one);
    }
    let one = &one;
    let kept = &Kept::here();
    std::thread::scope(|scope| {
        let helpers: Vec<_> = srcs[1..]
            .iter()
            .map(|&s| {
                std::thread::Builder::new()
                    .name("yonk-parse".into())
                    .stack_size(HELPER_STACK_BYTES)
                    .spawn_scoped(scope, move || kept.with(|| one(s)))
                    .ok()
            })
            .collect();
        let mut first = Some(one(srcs[0]));
        let mut helpers = helpers.into_iter();
        std::array::from_fn(|i| {
            if i == 0 {
                return first.take().unwrap_or(Err(ParseError::NoTree(lang)));
            }
            match helpers.next().flatten() {
                Some(handle) => handle.join().unwrap_or(Err(ParseError::NoTree(lang))),
                // The thread could not start: parse here instead.
                None => one(srcs[i]),
            }
        })
    })
}

/// Whether this thread starts helper threads to parse `total_bytes` of source.
fn threaded(total_bytes: usize) -> bool {
    match PARSE_THREADS.with(std::cell::Cell::get) {
        ParseThreads::Auto => threads_pay(total_bytes, cores(), load_average),
        ParseThreads::Serial => false,
        ParseThreads::Always => true,
    }
}

#[cfg(test)]
thread_local! {
    /// How many helper threads [`beside`] started for this thread.
    pub(crate) static BESIDE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Run `f`, which may ask for the answer of `ask`, work on `total_bytes` of
/// other source. Where threads pay, `ask` starts at once on a helper thread; else
/// it runs when `f` asks. The answer is `None` if the helper panicked. When `f`
/// ends without asking, the helper's next parse is cancelled, so `ask` must not
/// have any effect.
pub(crate) fn beside<T: Send, R>(
    total_bytes: usize,
    ask: impl Fn() -> T + Sync,
    f: impl FnOnce(&mut dyn FnMut() -> Option<T>) -> R,
) -> R {
    if !threaded(total_bytes) {
        return f(&mut || Some(ask()));
    }
    #[cfg(test)]
    BESIDE.set(BESIDE.get() + 1);
    let stop = Arc::new(AtomicBool::new(false));
    let kept = Kept::here().apart();
    let mode = PARSE_THREADS.with(std::cell::Cell::get);
    #[cfg(test)]
    let no_clock = NO_PARSE_CLOCK.with(std::cell::Cell::get);
    let (ask, flag) = (&ask, &stop);
    std::thread::scope(|scope| {
        let work = move || {
            #[cfg(test)]
            NO_PARSE_CLOCK.with(|c| c.set(no_clock));
            kept.with(|| with_parse_threads(mode, || with_abort(flag, ask)))
        };
        let mut helper = std::thread::Builder::new()
            .name("yonk-beside".into())
            .stack_size(HELPER_STACK_BYTES)
            .spawn_scoped(scope, work)
            .ok();
        let out = f(&mut || match helper.take() {
            Some(helper) => helper.join().ok(),
            // It could not start, or this is the second time.
            None => Some(ask()),
        });
        stop.store(true, Ordering::Relaxed);
        // Joined here, as the scope would pass a panic of the helper on.
        if let Some(helper) = helper {
            drop(helper.join());
        }
        out
    })
}

/// Whether [`parse_entities_many`] and the merge's parse of base, ours and
/// theirs may use helper threads. Only for the differential tests and the
/// speed-budget bench (bead yonk-slg.69), which compare the two paths: the
/// merge always runs with [`ParseThreads::Auto`].
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseThreads {
    /// Threads when the sources are big enough, the machine has more than
    /// one core and it is not overloaded (see [`PARALLEL_MIN_BYTES`] and
    /// [`MAX_LOAD_PER_CORE`]). The default.
    Auto,
    /// Every source on the calling thread, one after another.
    Serial,
    /// Helper threads whatever the size and core count.
    Always,
}

thread_local! {
    /// The [`ParseThreads`] mode of the parses started on this thread.
    static PARSE_THREADS: std::cell::Cell<ParseThreads> =
        const { std::cell::Cell::new(ParseThreads::Auto) };
}

/// Run `f` with the multi-source parses it starts on this thread in `mode`,
/// then restore the previous mode (also when `f` panics). Results are the
/// same in every mode; only the threads used differ.
#[doc(hidden)]
pub fn with_parse_threads<T>(mode: ParseThreads, f: impl FnOnce() -> T) -> T {
    struct Restore(ParseThreads);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = PARSE_THREADS.try_with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(PARSE_THREADS.with(|c| c.replace(mode)));
    f()
}

thread_local! {
    /// The flag that cancels this thread's parses once set: another version
    /// of the same merge failed to parse, so this one is no longer needed
    /// (see [`parse_many`]). `None` outside such a merge.
    static ABORT: std::cell::RefCell<Option<Arc<AtomicBool>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `f` with [`ABORT`] set to `stop`, then restore what it was.
fn with_abort<T>(stop: &Arc<AtomicBool>, f: impl FnOnce() -> T) -> T {
    let prev = ABORT
        .try_with(|a| a.replace(Some(Arc::clone(stop))))
        .ok()
        .flatten();
    let out = f();
    let _ = ABORT.try_with(|a| a.replace(prev));
    out
}

/// How many cores this process may run on, or `None` if the platform
/// cannot say. Asked once: the answer can cost a few system calls (cgroup
/// quotas) on Linux.
fn cores() -> Option<usize> {
    static CORES: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *CORES.get_or_init(|| std::thread::available_parallelism().ok().map(|n| n.get()))
}

/// Use the calling thread at or above this one-minute load per available
/// core. On a quiet four-core Linux machine, the load sweep (yonk-jsyi)
/// found no serial / threaded median ratio below 0.95 through 8 spinners
/// per core on medium and large TypeScript, Python and Go merges. This
/// held for threads and processes, including a separate CPU cgroup.
/// At 16×, the default-clock run produced different merge strategies.
/// Keep the guard at the last passing load (tests/load_sweep.rs).
pub const MAX_LOAD_PER_CORE: f64 = 8.0;
const _: () = assert!(MAX_LOAD_PER_CORE >= 1.0);

/// Whether parsing sources of `total_bytes` in all on helper threads is
/// worth it, given the cores this process may use (`None`: unknown) and the
/// machine's load average. `load` is only asked when the size and core
/// count already allow threads, so a small merge never reads it; `None`
/// (unknown, or a value that is not a finite, non-negative number) keeps
/// the threads, as before the load check existed.
///
/// Serial when: the sources are smaller than [`PARALLEL_MIN_BYTES`], the
/// core count is unknown or 1, or the load is at least
/// [`MAX_LOAD_PER_CORE`] per core. Results are the same either way; only
/// the wall time differs.
fn threads_pay(
    total_bytes: usize,
    cores: Option<usize>,
    load: impl FnOnce() -> Option<f64>,
) -> bool {
    if total_bytes < PARALLEL_MIN_BYTES {
        return false;
    }
    let Some(cores) = cores.filter(|&n| n > 1) else {
        return false;
    };
    load_allows_threads(cores, load(), MAX_LOAD_PER_CORE)
}

/// Compare load to available cores before applying any worker caps.
pub(crate) fn load_allows_threads(cores: usize, load: Option<f64>, max_per_core: f64) -> bool {
    match load.filter(|l| l.is_finite() && *l >= 0.0) {
        // Precision loss only past 2^52 cores.
        #[allow(clippy::cast_precision_loss)]
        Some(load) => load < cores as f64 * max_per_core,
        None => true,
    }
}

/// The machine's 1-minute load average, or `None` where it cannot be read
/// cheaply: read from `/proc/loadavg` on Linux and Android (one small file,
/// no new dependency), `None` elsewhere. Never panics.
pub(crate) fn load_average() -> Option<f64> {
    #[cfg(test)]
    if let Some(load) = LOAD_OVERRIDE.with(std::cell::Cell::get) {
        return load;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|s| parse_loadavg(&s))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        None
    }
}

/// The first field of a `/proc/loadavg` line (`"0.69 3.41 6.67 1/185
/// 22056"`), or `None` if it is missing or not a number.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "android", test)),
    allow(dead_code)
)]
fn parse_loadavg(s: &str) -> Option<f64> {
    s.split_ascii_whitespace().next()?.parse().ok()
}

#[cfg(test)]
thread_local! {
    /// Test-only: the load average [`load_average`] reports on this thread
    /// (`Some(None)`: unknown), so tests that count where parses ran do not
    /// depend on how busy the machine is.
    static LOAD_OVERRIDE: std::cell::Cell<Option<Option<f64>>> =
        const { std::cell::Cell::new(None) };
}

/// Test-only: run `f` with [`load_average`] reporting `load` on this
/// thread, then restore the previous value.
#[cfg(test)]
pub(crate) fn with_load_average<T>(load: Option<f64>, f: impl FnOnce() -> T) -> T {
    let prev = LOAD_OVERRIDE.with(|c| c.replace(Some(load)));
    let out = f();
    LOAD_OVERRIDE.with(|c| c.set(prev));
    out
}

/// One file parsed once: its entities and the error-free syntax tree they
/// were collected from, so callers that also walk the tree (the semantic
/// checks' identifier scan) don't parse the same text again.
pub(crate) struct Parsed {
    /// The entities, exactly as [`parse_entities`] returns them.
    pub entities: Vec<Entity>,
    /// The tree the entities came from (the fallback grammar's tree when the
    /// pack retried). It has no error or missing node.
    pub tree: Tree,
}

/// [`parse_entities`] that also hands back the syntax tree. One parse per
/// grammar tried, same errors, same fallback.
pub(crate) fn parse_with_tree(lang: Language, src: &str) -> Result<Parsed, ParseError> {
    let (tree, mut items) = parse_items(lang, src)?;
    drop_repeated_statements(&mut items);
    Ok(Parsed {
        entities: tile(src, items),
        tree,
    })
}

/// [`parse_with_tree`] for the merge, from the same single parse: also
/// hands back the entities with statements whose key repeats in the file,
/// and calls keyed by their callee alone (`app.use(logger)`, key
/// `app.use(…)`), kept as [`EntityKind::Statement`] entities numbered by
/// order within their key: `app.use(…)#1`, `app.use(…)#2`. The merge pairs
/// them by that order only where it is safe, and folds them back into the
/// code around them otherwise (`merge/groups.rs`). Without such statements
/// both lists are the same.
pub(crate) fn parse_for_merge(
    lang: Language,
    src: &str,
) -> Result<(Parsed, Vec<Entity>), ParseError> {
    let (tree, items) = parse_items(lang, src)?;
    let seen = statement_counts(&items);
    if seen.iter().all(|(k, &n)| !grouped(k, n)) {
        let entities = tile(src, items);
        let numbered = entities.clone();
        return Ok((Parsed { entities, tree }, numbered));
    }
    let mut numbered = items.clone();
    number_repeated_statements(&mut numbered, &seen);
    let mut plain = items;
    drop_grouped(&mut plain, &seen);
    Ok((
        Parsed {
            entities: tile(src, plain),
            tree,
        },
        tile(src, numbered),
    ))
}

/// Whether one of the three parsed versions of a file has a syntax error that
/// the grammar let pass ([`LanguagePack::missed_error`]).
pub(crate) fn missed_error(lang: Language, parses: [&Parsed; 3]) -> bool {
    pack(lang).is_some_and(|p| parses.iter().any(|v| p.missed_error(v.tree.root_node())))
}

/// Whether `merged` has a syntax error that the grammar let pass and none of
/// the three versions it was made from has one: each side deleted another
/// statement of a Python `if`, and nothing but its comments is left.
pub(crate) fn error_added(lang: Language, parses: [&Parsed; 3], merged: &Parsed) -> bool {
    missed_error(lang, [merged; 3]) && !missed_error(lang, parses)
}

/// [`parse_for_merge`] on every source in `srcs`, on helper threads when
/// they are big enough (see [`parse_entities_many`]).
pub(crate) fn parse_for_merge_many<const N: usize>(
    lang: Language,
    srcs: [&str; N],
) -> [Result<(Parsed, Vec<Entity>), ParseError>; N] {
    parse_many(lang, srcs, parse_for_merge, true)
}

/// One parse of `src`: the tree and every item collected from it.
fn parse_items(lang: Language, src: &str) -> Result<(Tree, Vec<Item>), ParseError> {
    let (grammar, tree) = tree_and_grammar(lang, src)?;
    let mut items = Vec::new();
    grammar.pack.collect(tree.root_node(), src, &mut items);
    Ok((tree, items))
}

/// The tree of [`parse_with_tree`], for who needs no entities.
pub(crate) fn parse_tree(lang: Language, src: &str) -> Result<Tree, ParseError> {
    tree_and_grammar(lang, src).map(|(_, tree)| tree)
}

/// One parse of `src`, retrying with the pack's fallback grammar on a syntax
/// error, and the grammar that read it.
fn tree_and_grammar(lang: Language, src: &str) -> Result<(Grammar, Tree), ParseError> {
    let parse = |grammar: Grammar| {
        let tree = kept::tree(grammar.slot, src, || fresh_tree(lang, grammar, src))?;
        Ok((grammar, tree))
    };
    let grammar = grammar_for(lang).ok_or(ParseError::Grammar(lang))?;
    match parse(grammar) {
        Err(ParseError::Syntax { .. }) if grammar.pack.fallback().is_some() => {
            let retry = grammar.pack.fallback().and_then(grammar_for);
            parse(retry.ok_or(ParseError::Grammar(lang))?)
        }
        other => other,
    }
}

/// A registered pack's grammar. `slot` indexes this thread's parser cache;
/// there is one slot per registered pack.
#[derive(Clone, Copy)]
struct Grammar {
    slot: usize,
    pack: &'static dyn LanguagePack,
}

impl Grammar {
    /// Number of registered packs, so of parser slots per thread.
    const COUNT: usize = count_packs(MODULES);

    fn language(self) -> tree_sitter::Language {
        self.pack.grammar()
    }
}

/// Total packs over `modules` (a `const fn`, so the cache can be an array).
const fn count_packs(modules: &[&[&dyn LanguagePack]]) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i < modules.len() {
        n += modules[i].len();
        i += 1;
    }
    n
}

thread_local! {
    /// One parser per grammar per thread, created on first use, so the merge
    /// driver doesn't pay parser setup for every file it parses.
    static PARSERS: std::cell::RefCell<[Option<Parser>; Grammar::COUNT]> =
        const { std::cell::RefCell::new([const { None }; Grammar::COUNT]) };
}

#[cfg(test)]
thread_local! {
    /// How many parsers this thread has created (tests check reuse).
    pub(super) static PARSERS_CREATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many parses this thread ran through the parser cache.
    pub(super) static CACHED_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Build a fresh parser for `grammar`.
fn new_parser(lang: Language, grammar: Grammar) -> Result<Parser, ParseError> {
    #[cfg(test)]
    PARSERS_CREATED.with(|n| n.set(n.get() + 1));
    let mut parser = Parser::new();
    parser
        .set_language(&grammar.language())
        .map_err(|_| ParseError::Grammar(lang))?;
    Ok(parser)
}

/// Run `f` with this thread's cached parser for `grammar`, creating it on
/// first use. If the cache is unavailable (re-entered, or the thread is
/// shutting down) a throwaway parser is used instead, so this never panics.
fn with_parser<T>(
    lang: Language,
    grammar: Grammar,
    f: impl FnOnce(&mut Parser) -> T,
) -> Result<T, ParseError> {
    #[cfg(test)]
    CACHED_PARSES.with(|n| n.set(n.get() + 1));
    let mut f = Some(f);
    let cached = PARSERS.try_with(|cell| {
        let Ok(mut slots) = cell.try_borrow_mut() else {
            return None;
        };
        let slot = slots.get_mut(grammar.slot)?;
        let parser = match slot {
            Some(p) => p,
            None => slot.insert(match new_parser(lang, grammar) {
                Ok(p) => p,
                Err(e) => return Some(Err(e)),
            }),
        };
        // Clear any state a previous, interrupted parse may have left.
        parser.reset();
        f.take().map(|f| Ok(f(parser)))
    });
    match cached {
        Ok(Some(result)) => result,
        _ => {
            let mut parser = new_parser(lang, grammar)?;
            match f.take() {
                Some(f) => Ok(f(&mut parser)),
                None => Err(ParseError::NoTree(lang)),
            }
        }
    }
}

/// Parse `src` with `grammar`. The tree has no error or missing node.
fn fresh_tree(lang: Language, grammar: Grammar, src: &str) -> Result<Tree, ParseError> {
    #[cfg(test)]
    tests::record_attempt(&grammar.language());
    let padded = (grammar.pack.needs_final_newline() && !src.is_empty() && !src.ends_with('\n'))
        .then(|| format!("{src}\n"));
    let input = padded.as_deref().unwrap_or(src);
    let mut tree = with_parser(lang, grammar, |parser| bounded_parse(parser, input))?.map_err(
        |cancelled| match cancelled {
            Some(Cancelled) => ParseError::Cancelled(lang),
            None => ParseError::NoTree(lang),
        },
    )?;
    if padded.is_some() {
        drop_added_newline(&mut tree, src);
    }
    let mut masked = None;
    if let Some((better, copy)) = import_type::reparse(lang, grammar, &tree, src) {
        tree = better;
        masked = Some(copy);
    }
    if tree.root_node().has_error() {
        let input = masked.as_ref().map_or(src, |m| m.src.as_str());
        tree = jsx_text::reparse(lang, grammar, &tree, input)
            .filter(|tree| masked.as_ref().map_or(true, |m| m.fits(tree)))
            .ok_or_else(|| {
                let at = first_error(tree.root_node()).unwrap_or(0);
                let offset = masked.as_ref().map_or(at, |m| m.original(at));
                ParseError::Syntax { lang, offset }
            })?;
    }
    if let Some(masked) = &masked {
        masked.restore(&mut tree);
    }
    Ok(tree)
}

/// Shrink a tree parsed from `src` plus a newline (see
/// [`LanguagePack::needs_final_newline`]) back to `src`, so no node's range
/// reaches past the source.
fn drop_added_newline(tree: &mut Tree, src: &str) {
    let row = src.bytes().filter(|&b| b == b'\n').count();
    let column = src.len() - src.rfind('\n').map_or(0, |i| i + 1);
    let end = tree_sitter::Point { row, column };
    tree.edit(&tree_sitter::InputEdit {
        start_byte: src.len(),
        old_end_byte: src.len() + 1,
        new_end_byte: src.len(),
        start_position: end,
        old_end_position: tree_sitter::Point {
            row: row + 1,
            column: 0,
        },
        new_end_position: end,
    });
}

/// Limits on one tree-sitter parse (bead yonk-slg.43). tree-sitter calls
/// the progress callback about once per 100 parser operations (a "tick").
/// Well-formed code takes about one tick per 100 bytes and never more than
/// about 10 ticks without reaching a new byte offset (measured on every
/// TS/JS/Python/Go/Rust file in this repository), but error recovery on
/// some garbage inputs spins at one offset with memory growing without
/// bound. A parse over any limit is cancelled and reported as
/// [`ParseError::Cancelled`], so the caller falls back to the line merge.
#[derive(Debug, Clone, Copy)]
struct ParseLimits {
    /// Ticks in a row the parse may take without reaching a new byte offset
    /// before the end of the source's text (trailing whitespace excluded).
    /// Deterministic, and catches the spin early whatever the file size.
    stall_ticks: usize,
    /// Ticks allowed in all: this many per source byte...
    ticks_per_byte: usize,
    /// ...plus this many.
    tick_floor: usize,
    /// Wall-clock cap, a backstop for slow or loaded machines, read only
    /// every [`ParseLimits::CLOCK_EVERY`] ticks. `None` when
    /// [`PARSE_CLOCK_ENV`] turns it off.
    time: Option<std::time::Duration>,
}

/// Environment variable that turns the parse wall-clock cap off when set to
/// `0` or `off`, leaving only the deterministic tick limits. For tests that
/// check what the entity merge does on big files (bench_regress_*): on a
/// loaded machine the clock could cancel the parse and silently swap in the
/// line merge, which made those tests flaky (beads yonk-tr7g, yonk-z6c8).
pub(crate) const PARSE_CLOCK_ENV: &str = "YONK_PARSE_CLOCK";

/// Whether a [`PARSE_CLOCK_ENV`] value leaves the wall-clock cap on: any
/// value but `0` or `off` (case-insensitive), or no value, does.
fn parse_clock_on(value: Option<&std::ffi::OsStr>) -> bool {
    !value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("off"))
}

/// [`parse_clock_on`] for this process's environment, read once, and not
/// turned off for this thread by [`without_parse_clock`] (tests only).
fn parse_clock_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    #[cfg(test)]
    if NO_PARSE_CLOCK.with(std::cell::Cell::get) {
        return false;
    }
    *ON.get_or_init(|| parse_clock_on(std::env::var_os(PARSE_CLOCK_ENV).as_deref()))
}

#[cfg(test)]
thread_local! {
    /// Set by [`without_parse_clock`]: parses on this thread (and the
    /// helper threads [`parse_many`] starts for it) have no wall-clock cap.
    static NO_PARSE_CLOCK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with the parse wall-clock cap off on this thread, like
/// [`PARSE_CLOCK_ENV`]`=0` does for a whole process, and only the clock:
/// the deterministic tick limits stay. For in-process tests whose result
/// must not depend on machine load: a big file (the workspace's own
/// `merge.rs`) parsed under load could run past the clock, be cancelled and
/// silently take the line merge (bead yonk-6q53).
#[cfg(test)]
pub(crate) fn without_parse_clock<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            NO_PARSE_CLOCK.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(NO_PARSE_CLOCK.with(|c| c.replace(true)));
    f()
}

impl ParseLimits {
    /// Ticks between clock reads, so a normal parse reads it a few times.
    const CLOCK_EVERY: usize = 16;

    /// The limits for a source of `len` bytes: a stall of 50 ticks (5x the
    /// worst seen on normal code), one tick per byte in all (about 60x), and
    /// one second plus one more per 256 KiB (no clock if
    /// [`PARSE_CLOCK_ENV`] turns it off).
    fn for_len(len: usize) -> Self {
        Self::for_len_clock(len, parse_clock_enabled())
    }

    /// [`ParseLimits::for_len`] with the wall-clock cap on or off.
    fn for_len_clock(len: usize, clock: bool) -> Self {
        let extra_secs = u64::try_from(len / (256 * 1024)).unwrap_or(u64::MAX);
        Self {
            stall_ticks: 50,
            ticks_per_byte: 1,
            tick_floor: 2_000,
            time: clock.then(|| std::time::Duration::from_secs(1u64.saturating_add(extra_secs))),
        }
    }
}

/// The wall clock for [`ParseLimits::time`]. `wasm32-unknown-unknown` (the
/// browser playground, `crates/yonk-wasm`) has no clock and
/// `std::time::Instant::now` panics there, so the tick budgets alone bound
/// the parse on that target.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
struct ParseClock(std::time::Instant);

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
impl ParseClock {
    fn start() -> Self {
        Self(std::time::Instant::now())
    }

    fn past(&self, limit: std::time::Duration) -> bool {
        self.0.elapsed() > limit
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
struct ParseClock;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
impl ParseClock {
    fn start() -> Self {
        Self
    }

    fn past(&self, _limit: std::time::Duration) -> bool {
        false
    }
}

/// A parse cancelled by [`bounded_parse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cancelled;

/// Which [`ParseLimits`] limit (or [`ABORT`]) cancelled a parse, checked in
/// this order. Recorded in test builds so a test can assert *why* a parse
/// stopped instead of inferring it from a tick count: the hang test once
/// failed with "48 vs 52 ticks" when the clock fired first under load
/// (beads yonk-4tgj, yonk-d82a).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CancelBy {
    Stall,
    Budget,
    Abort,
    Clock,
}

/// Parse `src` within [`ParseLimits::for_len`]. `Err(Some(Cancelled))` for a
/// cancelled parse, `Err(None)` if tree-sitter produced no tree otherwise.
fn bounded_parse(parser: &mut Parser, src: &str) -> Result<Tree, Option<Cancelled>> {
    bounded_parse_with(parser, src, ParseLimits::for_len(src.len()))
}

/// [`bounded_parse`] with explicit limits, for tests.
fn bounded_parse_with(
    parser: &mut Parser,
    src: &str,
    limits: ParseLimits,
) -> Result<Tree, Option<Cancelled>> {
    let bytes = src.as_bytes();
    let budget = limits
        .tick_floor
        .saturating_add(src.len().saturating_mul(limits.ticks_per_byte));
    let start = ParseClock::start();
    let mut ticks = 0usize;
    // Furthest byte offset reached, and the tick that reached it.
    let (mut furthest, mut furthest_tick) = (0usize, 0usize);
    let mut cancelled = false;
    let body_end = src.trim_end().len();
    // Set when another version of the same merge failed (bead yonk-hnf5).
    let abort = ABORT.try_with(|a| a.borrow().clone()).ok().flatten();
    let mut progress = |state: &tree_sitter::ParseState| {
        ticks += 1;
        let offset = state.current_byte_offset();
        if offset > furthest {
            (furthest, furthest_tick) = (offset, ticks);
        }
        // After the last token the parser balances the finished tree with
        // no new offset to report (for up to ~1 tick per 400 bytes), so
        // stalls there are left to the total budget.
        let stalled = offset < body_end && ticks - furthest_tick > limits.stall_ticks;
        #[cfg(test)]
        if offset < body_end {
            tests::record_stall(ticks - furthest_tick);
        }
        let by = if stalled {
            Some(CancelBy::Stall)
        } else if ticks > budget {
            Some(CancelBy::Budget)
        } else if abort.as_ref().is_some_and(|a| a.load(Ordering::Relaxed)) {
            Some(CancelBy::Abort)
        } else if limits
            .time
            .is_some_and(|time| ticks % ParseLimits::CLOCK_EVERY == 0 && start.past(time))
        {
            Some(CancelBy::Clock)
        } else {
            None
        };
        #[cfg(test)]
        tests::record_cancel(by);
        cancelled = by.is_some();
        if cancelled {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    };
    #[cfg(test)]
    tests::record_cancel(None);
    let options = tree_sitter::ParseOptions::new().progress_callback(&mut progress);
    let tree = parser.parse_with_options(
        &mut |i, _| bytes.get(i..).unwrap_or_default(),
        None,
        Some(options),
    );
    #[cfg(test)]
    tests::record_ticks(ticks);
    if cancelled {
        // A cancelled parse leaves its state in the parser, and the next
        // parse would resume it: reset so the cached parser starts clean.
        parser.reset();
        return Err(Some(Cancelled));
    }
    tree.ok_or(None)
}

/// Suffix of a statement key made of a callee alone (`app.use(…)`): a call
/// whose first argument is not a plain string. Only the merge keeps such
/// statements ([`parse_for_merge`]), numbered by order.
pub(crate) const CALLEE_GROUP: &str = "(…)";

/// Each [`EntityKind::Statement`] item's key, with how many items share it.
fn statement_counts(items: &[Item]) -> HashMap<String, usize> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for i in items.iter().filter(|i| i.kind == EntityKind::Statement) {
        *seen.entry(i.name.clone()).or_insert(0) += 1;
    }
    seen
}

/// Whether a statement key with `n` items is grouped: repeated, or a
/// callee alone.
fn grouped(name: &str, n: usize) -> bool {
    n > 1 || name.ends_with(CALLEE_GROUP)
}

/// Drop grouped [`EntityKind::Statement`] items (a key that occurs more
/// than once in the file, or a callee alone), so they stay interstitial as
/// before: pairing statements by position is a guess.
fn drop_repeated_statements(items: &mut Vec<Item>) {
    let seen = statement_counts(items);
    if seen.iter().any(|(k, &n)| grouped(k, n)) {
        drop_grouped(items, &seen);
    }
}

/// Drop the grouped [`EntityKind::Statement`] items, `seen` being
/// [`statement_counts`] of `items`.
fn drop_grouped(items: &mut Vec<Item>, seen: &HashMap<String, usize>) {
    items.retain(|i| {
        i.kind != EntityKind::Statement || !seen.get(&i.name).is_some_and(|&n| grouped(&i.name, n))
    });
}

/// Number grouped [`EntityKind::Statement`] items by order within their
/// key, from 1: `app.use(…)#1`, `app.use(…)#2`. `seen` is
/// [`statement_counts`] of `items`.
fn number_repeated_statements(items: &mut [Item], seen: &HashMap<String, usize>) {
    let mut order: HashMap<String, usize> = HashMap::new();
    for i in items.iter_mut().filter(|i| i.kind == EntityKind::Statement) {
        if seen.get(&i.name).is_some_and(|&n| grouped(&i.name, n)) {
            let k = order.entry(i.name.clone()).or_insert(0);
            *k += 1;
            i.name = format!("{}#{k}", i.name);
        }
    }
}

/// Normalize the key of a top-level statement: whitespace runs collapse to
/// one space, `%` is escaped as `%25` and `#` as `%23` (in that order, so the
/// escaping is one-to-one) so a key never looks like the parser's `#n`
/// duplicate suffix. `None` for an empty or multi-line key, which is not
/// stable enough to match by.
pub(crate) fn statement_key(raw: &str) -> Option<String> {
    if raw.contains('\n') || raw.trim().is_empty() {
        return None;
    }
    let words: Vec<String> = raw
        .split_whitespace()
        .map(|w| w.replace('%', "%25").replace('#', "%23"))
        .collect();
    Some(words.join(" "))
}

/// Undo the key escapes (`%23` `#`, `%25` `%`, `%2E` `.`, `%2F` `/`) in one
/// left-to-right pass, so an escaped `%` is never read as the start of
/// another escape. Any other `%` stays as written.
pub(crate) fn unescape_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut rest = key;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let (ch, skip) = match tail.get(1..3) {
            Some("23") => ('#', 3),
            Some("25") => ('%', 3),
            Some("2E") => ('.', 3),
            Some("2F") => ('/', 3),
            _ => ('%', 1),
        };
        out.push(ch);
        rest = &tail[skip..];
    }
    out.push_str(rest);
    out
}

/// Push a [`EntityKind::Statement`] item for `node` (spanning `start..` its
/// end) if `key` is one.
pub(crate) fn push_statement(items: &mut Vec<Item>, key: Option<String>, start: usize, node: Node) {
    if let Some(name) = key {
        items.push(Item {
            kind: EntityKind::Statement,
            name,
            start,
            end: node.end_byte(),
        });
    }
}

/// Byte offset of the first error or missing node under `node`.
fn first_error(node: Node) -> Option<usize> {
    if node.is_error() || node.is_missing() {
        return Some(node.start_byte());
    }
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .filter(|c| c.has_error())
        .find_map(first_error);
    found.or(node.has_error().then(|| node.start_byte()))
}

/// A named entity found by a language collector, before tiling.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub kind: EntityKind,
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// Node kinds that annotate the node after them (comments, decorators).
fn is_annotation(kind: &str) -> bool {
    matches!(kind, "comment" | "decorator")
}

/// Start of `children[idx]` extended back over the comments and decorators
/// that annotate it: a run of annotation siblings, each on its own line, with
/// no blank line between them and the node.
pub(crate) fn leading_start(children: &[Node], idx: usize, src: &str) -> usize {
    leading_start_with(children, idx, src, is_annotation)
}

/// [`leading_start`] for a language whose annotations are other node kinds
/// (Rust's `line_comment` and `attribute_item`, say).
pub(crate) fn leading_start_with(
    children: &[Node],
    idx: usize,
    src: &str,
    is_annotation: impl Fn(&str) -> bool,
) -> usize {
    let bytes = src.as_bytes();
    let mut start = children[idx].start_byte();
    for prev in children[..idx].iter().rev() {
        if !is_annotation(prev.kind()) {
            break;
        }
        let gap = &bytes[prev.end_byte()..start];
        let newlines = gap.iter().filter(|&&b| b == b'\n').count();
        if !gap.iter().all(u8::is_ascii_whitespace) || newlines > 1 {
            break;
        }
        // A comment trailing code on the same line belongs to that code.
        if !starts_line(bytes, prev.start_byte()) {
            break;
        }
        start = prev.start_byte();
    }
    start
}

/// Whether only spaces or tabs precede `pos` on its line.
fn starts_line(bytes: &[u8], pos: usize) -> bool {
    bytes[..pos]
        .iter()
        .rev()
        .take_while(|&&b| b != b'\n')
        .all(|&b| b == b' ' || b == b'\t')
}

/// Separates a top-level block's label from the name of a definition nested
/// in it: `if TYPE_CHECKING/foo`, `try/except ImportError/Bar.m`.
pub(crate) const BLOCK_SEP: char = '/';

/// How deep top-level blocks nest before their definitions stop being
/// extracted (`try` in `if` in `with` ...): deeper ones stay in the gaps.
pub(crate) const MAX_BLOCK_DEPTH: usize = 4;

/// `scope` and `label` joined into a block scope, `label`'s whitespace runs
/// collapsed to one space so a re-wrapped condition keeps its name.
pub(crate) fn block_scope(scope: &str, label: &str) -> String {
    let mut out = String::with_capacity(scope.len() + label.len() + 1);
    out.push_str(scope);
    if !scope.is_empty() {
        out.push(BLOCK_SEP);
    }
    for (i, word) in label.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// `name` qualified by the block `scope` it is nested in (`scope/name`).
pub(crate) fn in_block(scope: &str, name: &str) -> String {
    format!("{scope}{BLOCK_SEP}{name}")
}

/// Whether `start..end` covers whole lines: only indentation before
/// `start` and only whitespace (or a `;`) after `end` on their lines. A
/// definition nested in a block becomes an entity only then, so tiling
/// never splits a line between it and the block's own code.
pub(crate) fn owns_lines(src: &str, start: usize, end: usize) -> bool {
    let bytes = src.as_bytes();
    start <= end
        && end <= bytes.len()
        && starts_line(bytes, start)
        && bytes[past_semicolon(bytes, end)..]
            .iter()
            .take_while(|&&b| b != b'\n')
            .all(u8::is_ascii_whitespace)
}

/// `pos` moved back over the indentation before it, if only indentation
/// precedes it on its line.
fn line_start(bytes: &[u8], pos: usize) -> usize {
    if !starts_line(bytes, pos) {
        return pos;
    }
    let mut s = pos;
    while s > 0 && matches!(bytes[s - 1], b' ' | b'\t') {
        s -= 1;
    }
    s
}

/// The source text of `node`.
pub(crate) fn text<'a>(node: Node, src: &'a str) -> &'a str {
    &src[node.byte_range()]
}

/// The source text of `node`'s field `field`, if present.
pub(crate) fn field_text<'a>(node: Node, field: &str, src: &'a str) -> Option<&'a str> {
    node.child_by_field_name(field).map(|n| text(n, src))
}

/// Named children of `node`, in order.
pub(crate) fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

/// How deep nested classes are split (`A.B.C.m` is depth 2). A class nested
/// deeper is kept whole, so pathological input can't recurse without bound.
pub(crate) const MAX_CLASS_NESTING: usize = 8;

/// Turn a class into `Class` (header) and `Method` (member) items; the gaps
/// between become interstitials during tiling. `members` are the class
/// body's named children; `member_name` picks the ones that become their own
/// entities and returns their name.
pub(crate) fn push_class(
    items: &mut Vec<Item>,
    class: &str,
    start: usize,
    end: usize,
    members: &[Node],
    src: &str,
    member_name: impl Fn(Node, &str) -> Option<String>,
) {
    push_class_with(
        items,
        class,
        start,
        end,
        members,
        src,
        member_name,
        is_annotation,
    );
}

/// [`push_class`] for a language whose comments and annotations are other
/// node kinds (Java's `line_comment` and `block_comment`, say): members'
/// leading runs of `is_annotation` siblings attach to them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_class_with(
    items: &mut Vec<Item>,
    class: &str,
    start: usize,
    end: usize,
    members: &[Node],
    src: &str,
    member_name: impl Fn(Node, &str) -> Option<String>,
    is_annotation: impl Fn(&str) -> bool + Copy,
) {
    let scope = Scope {
        member_name: &member_name,
        nested_members: &|_| None,
        is_annotation,
        src,
    };
    scope.push(items, EntityKind::Class, class, start, end, members, 0);
}

/// [`push_class`] that also splits nested classes: `nested_members` returns
/// the body members of a member that is itself a class (`None` for any other
/// member). A nested class `Outer.Inner` becomes a `Method` header item (up
/// to its first member) and its members `Outer.Inner.m`, recursively up to
/// [`MAX_CLASS_NESTING`] levels; a nested class without members stays whole.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_class_nested(
    items: &mut Vec<Item>,
    class: &str,
    start: usize,
    end: usize,
    members: &[Node],
    src: &str,
    member_name: impl Fn(Node, &str) -> Option<String>,
    nested_members: impl Fn(Node) -> Option<Vec<Node>>,
) {
    let scope = Scope {
        member_name: &member_name,
        nested_members: &nested_members,
        is_annotation,
        src,
    };
    scope.push(items, EntityKind::Class, class, start, end, members, 0);
}

/// The callbacks [`push_class_with`] and [`push_class_nested`] recurse with.
struct Scope<'a, A> {
    member_name: &'a dyn Fn(Node, &str) -> Option<String>,
    nested_members: &'a dyn Fn(Node) -> Option<Vec<Node>>,
    is_annotation: A,
    src: &'a str,
}

impl<A: Fn(&str) -> bool + Copy> Scope<'_, A> {
    /// Push the header item `kind` `class` spanning `start..end`, then one
    /// item per member, and cut the header back to the first member.
    #[allow(clippy::too_many_arguments)]
    fn push(
        &self,
        items: &mut Vec<Item>,
        kind: EntityKind,
        class: &str,
        start: usize,
        end: usize,
        members: &[Node],
        depth: usize,
    ) {
        let src = self.src;
        let bytes = src.as_bytes();
        let header_at = items.len();
        items.push(Item {
            kind,
            name: class.to_string(),
            start,
            end,
        });
        let mut first_member = None;
        for (i, member) in members.iter().enumerate() {
            let Some(name) = (self.member_name)(*member, src) else {
                continue;
            };
            let m_start = leading_start_with(members, i, src, self.is_annotation);
            first_member.get_or_insert_with(|| line_start(bytes, m_start));
            let m_name = format!("{class}.{name}");
            let m_end = past_semicolon(bytes, member.end_byte());
            let inner = if depth < MAX_CLASS_NESTING {
                (self.nested_members)(*member).filter(|m| !m.is_empty())
            } else {
                None
            };
            match inner {
                Some(inner) => self.push(
                    items,
                    EntityKind::Method,
                    &m_name,
                    m_start,
                    m_end,
                    &inner,
                    depth + 1,
                ),
                None => items.push(Item {
                    kind: EntityKind::Method,
                    name: m_name,
                    start: m_start,
                    end: m_end,
                }),
            }
        }
        if let Some(first) = first_member {
            items[header_at].end = first;
        }
    }
}

/// `pos` moved past a `;` that follows it on the same line (a field's
/// terminator is a sibling node, not part of the field).
fn past_semicolon(bytes: &[u8], pos: usize) -> usize {
    let mut e = pos;
    while e < bytes.len() && matches!(bytes[e], b' ' | b'\t') {
        e += 1;
    }
    if bytes.get(e) == Some(&b';') {
        e + 1
    } else {
        pos
    }
}

/// Fit the collected items to line boundaries, merge adjacent import blocks,
/// fill every gap with an interstitial and make names unique.
fn tile(src: &str, mut items: Vec<Item>) -> Vec<Entity> {
    let bytes = src.as_bytes();
    items.sort_by_key(|i| i.start);

    // Snap to whole lines where the entity owns them: indentation before the
    // start and trailing whitespace plus the newline after the end.
    let mut snapped: Vec<Item> = Vec::with_capacity(items.len());
    for mut item in items {
        let floor = snapped.last().map_or(0, |p| p.end);
        item.start = line_start(bytes, item.start).max(floor);
        item.end = item.end.max(item.start);
        let mut e = item.end;
        while e < bytes.len() && matches!(bytes[e], b' ' | b'\t' | b'\r') {
            e += 1;
        }
        if e < bytes.len() && bytes[e] == b'\n' {
            item.end = e + 1;
        } else if e == bytes.len() {
            item.end = e;
        }
        if item.end <= item.start {
            continue;
        }
        // One Import entity per contiguous block of imports.
        if let Some(prev) = snapped.last_mut() {
            if prev.kind == EntityKind::Import
                && item.kind == EntityKind::Import
                && bytes[prev.end..item.start]
                    .iter()
                    .all(u8::is_ascii_whitespace)
            {
                prev.end = item.end;
                continue;
            }
        }
        snapped.push(item);
    }

    // Fill gaps; interstitials are named after their neighbours.
    let mut out: Vec<Entity> = Vec::with_capacity(snapped.len() * 2 + 1);
    let mut pos = 0;
    let mut prev_name = "^".to_string();
    for item in snapped {
        if item.start > pos {
            out.push(Entity {
                kind: EntityKind::Interstitial,
                name: format!("{prev_name}|{}", item.name),
                span: pos..item.start,
            });
        }
        pos = item.end;
        prev_name.clone_from(&item.name);
        out.push(Entity {
            kind: item.kind,
            name: item.name,
            span: item.start..item.end,
        });
    }
    if pos < bytes.len() {
        out.push(Entity {
            kind: EntityKind::Interstitial,
            name: format!("{prev_name}|$"),
            span: pos..bytes.len(),
        });
    }

    // Duplicate keys (overloads, getter/setter pairs, repeated blocks) get a
    // `#n` suffix in source order so every key is unique.
    let mut seen: HashMap<(EntityKind, String), usize> = HashMap::new();
    for e in &mut out {
        let n = seen.entry((e.kind, e.name.clone())).or_insert(0);
        *n += 1;
        if *n > 1 {
            e.name = format!("{}#{}", e.name, n);
        }
    }
    out
}
