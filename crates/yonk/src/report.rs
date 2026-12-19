//! `yonk report [<path>...] [--merge <sha>]`: bundle the files of a bad merge
//! into a repro that can be attached to an issue (beads yonk-xpq.25,
//! yonk-rdgh).
//!
//! A wrong merge can only be fixed with its three inputs. This command
//! collects, for each file:
//!
//! - `base`, `ours`, `theirs`: the three versions git handed the driver;
//! - `yonk-result`: what `yonk merge` makes of them now;
//! - `git-result`: what `git merge-file` makes of them;
//! - `committed`: the result that was committed (or, during a merge, the
//!   working-tree file);
//! - `report.json`: yonk and git versions, the merge strategy yonk took, the
//!   conflict counts and a command to replay the merge.
//!
//! Which files: the paths given, or, with none, every conflicted file of a
//! merge in progress (the unmerged index entries); when there are none, or
//! for a merge commit, every file both sides changed since the merge base
//! (the files git handed the merge driver). One file gives the flat layout
//! above; several give one numbered folder each (`1/`, `2/`, ...) with that
//! layout, plus a top-level `report.json` that lists them.
//!
//! Which merge is reported (the same rules as `yonk check`): with `--merge`,
//! that merge commit (its first two parents are ours and theirs); without it,
//! the merge in progress (`HEAD` against `MERGE_HEAD`), else `HEAD`, which
//! must be a merge commit. The base is the merge base of ours and theirs.
//!
//! Redaction is on by default, so a private repo's code never leaves the
//! machine by accident (`--no-redact` turns it off): every identifier and
//! every word inside strings and comments is replaced by a stable placeholder
//! (`id1`, `Id2`), the same one in all files of the bundle. Keywords,
//! whitespace, punctuation and short numbers are kept, so the redacted files
//! parse to the same entity kinds, and since the mapping is one-to-one on
//! words, equal lines stay equal and different lines stay different: the line
//! merge and the entity matching see the same structure. The results are
//! recomputed from the redacted inputs, and `report.json` says whether the
//! merge outcome survived redaction.
//!
//! Output: a `.tar.gz` (or `.tgz`) file, or a directory for any other path.
//! Default: `yonk-report.tar.gz`. Local git only, no network.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::json;
use yonk_core::line;
use yonk_core::merge::{merge_files_report, FallbackReason, MergeReport, MergeStrategy};
use yonk_core::stats::strategy_name;
use yonk_core::{Language, MergeError, MergeOptions, MergeOutcome};

/// Name of the top-level folder inside the archive.
const BUNDLE_DIR: &str = "yonk-report";

#[derive(Args, Debug)]
pub struct ReportArgs {
    /// The files that merged badly, as paths in the repo. Default: every conflicted file of the merge in progress, else every file both sides changed.
    #[arg(value_name = "PATH")]
    paths: Vec<PathBuf>,
    /// The merge commit that produced it. Default: the merge in progress, else `HEAD`.
    #[arg(long, value_name = "SHA")]
    merge: Option<String>,
    /// Where to write: a `.tar.gz`/`.tgz` file, or a directory for any other path.
    #[arg(short, long, value_name = "PATH", default_value = "yonk-report.tar.gz")]
    out: PathBuf,
    /// Keep the code as it is. Without this, identifiers, strings and comments are redacted.
    #[arg(long)]
    no_redact: bool,
    /// Redact identifiers, strings and comments (the default).
    #[arg(long, conflicts_with = "no_redact")]
    redact: bool,
}

pub fn run(args: ReportArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let top = PathBuf::from(git(&cwd, &["rev-parse", "--show-toplevel"])?);
    let merge = find_merge(&top, args.merge.as_deref())?;

    let explicit = !args.paths.is_empty();
    let rels: Vec<String> = if explicit {
        let mut seen = HashSet::new();
        let mut rels = Vec::new();
        for p in &args.paths {
            let rel = repo_path(&cwd, &top, p)?;
            if seen.insert(rel.clone()) {
                rels.push(rel);
            }
        }
        rels
    } else {
        let rels = conflicted_paths(&top, &merge)?;
        if rels.is_empty() {
            bail!(
                "no conflicted file in this merge, and no file both sides changed; \
                 pass the paths to report"
            );
        }
        rels
    };

    let mut inputs = Vec::with_capacity(rels.len());
    for rel in rels {
        match load_inputs(&top, &merge, rel) {
            Ok(input) => inputs.push(input),
            // A listed path the user did not name (a binary file, say) is
            // skipped with a note; a named one is an error.
            Err(e) if !explicit => eprintln!("yonk report: skipped: {e:#}"),
            Err(e) => return Err(e),
        }
    }
    if inputs.is_empty() {
        bail!("no text file to report in this merge");
    }

    let redact = !args.no_redact;
    let bundle = build(&inputs, redact, &merge);
    write_bundle(&args.out, &bundle)?;

    eprintln!(
        "yonk report: wrote {} ({} file{}, {}){}",
        args.out.display(),
        inputs.len(),
        if inputs.len() == 1 { "" } else { "s" },
        if redact { "redacted" } else { "NOT redacted" },
        if redact {
            ". Check it before you attach it"
        } else {
            ""
        }
    );
    if bundle.redaction_changed_outcome {
        eprintln!(
            "yonk report: redaction changed the merge outcome; the bundle may not reproduce \
             the bug. If you can share the code, rerun with --no-redact."
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// The inputs of one file.
fn load_inputs(top: &Path, merge: &MergeRevs, rel: String) -> Result<Inputs> {
    let blob = |rev: &str| read_blob(top, rev, &rel);
    let base = match &merge.base {
        Some(b) => blob(b)?,
        None => None,
    };
    let ours = blob(&merge.ours)?;
    let theirs = blob(&merge.theirs)?;
    let committed = match &merge.commit {
        Some(c) => blob(c)?,
        None => match std::fs::read(top.join(&rel)) {
            Ok(bytes) => Some(text(bytes, &format!("the working-tree file {rel}"))?),
            Err(_) => None,
        },
    };
    if ours.is_none() && theirs.is_none() {
        bail!("{rel} is in neither side of the merge");
    }
    Ok(Inputs {
        path: rel,
        present: [base.is_some(), ours.is_some(), theirs.is_some()],
        base: base.unwrap_or_default(),
        ours: ours.unwrap_or_default(),
        theirs: theirs.unwrap_or_default(),
        committed,
    })
}

/// The files to report when none is named: the unmerged paths of a merge in
/// progress; when there are none, or for a merge commit, every file both
/// sides changed since the merge base (every file when there is no base and
/// the sides differ). Sorted, `/`-separated paths in the repo.
fn conflicted_paths(top: &Path, merge: &MergeRevs) -> Result<Vec<String>> {
    let split = |s: String| -> Vec<String> {
        s.split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    };
    if merge.commit.is_none() {
        let mut unmerged = split(git_raw(
            top,
            &["diff", "--name-only", "-z", "--diff-filter=U"],
        )?);
        unmerged.sort();
        unmerged.dedup();
        if !unmerged.is_empty() {
            return Ok(unmerged);
        }
    }
    let changed = |from: &str, to: &str| -> Result<Vec<String>> {
        Ok(split(git_raw(
            top,
            &["diff", "--name-only", "-z", "--no-renames", from, to, "--"],
        )?))
    };
    let mut paths = match &merge.base {
        Some(base) => {
            let theirs: HashSet<String> = changed(base, &merge.theirs)?.into_iter().collect();
            changed(base, &merge.ours)?
                .into_iter()
                .filter(|p| theirs.contains(p))
                .collect()
        }
        None => changed(&merge.ours, &merge.theirs)?,
    };
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// The three inputs and the committed result for one file.
struct Inputs {
    /// Path in the repo, `/`-separated.
    path: String,
    /// Whether base, ours and theirs have the file (a missing one is empty).
    present: [bool; 3],
    base: String,
    ours: String,
    theirs: String,
    committed: Option<String>,
}

/// The revisions of the merge being reported.
struct MergeRevs {
    /// The merge commit; `None` for a merge in progress.
    commit: Option<String>,
    ours: String,
    theirs: String,
    /// `None` when ours and theirs share no history.
    base: Option<String>,
}

/// The files of a bundle (name, contents), plus what `run` reports.
struct Bundle {
    files: Vec<(String, String)>,
    redaction_changed_outcome: bool,
}

/// One file's part of a bundle: its files (without `report.json`), its
/// manifest, and whether redaction changed its merge outcome.
struct FileBundle {
    files: Vec<(String, String)>,
    manifest: serde_json::Value,
    redaction_changed_outcome: bool,
}

/// The bundle for every input. One file keeps the flat layout; several get
/// a numbered folder each and a top-level `report.json` listing them. One
/// redactor covers all files, so a name shared between files gets the same
/// placeholder everywhere.
fn build(inputs: &[Inputs], redact: bool, merge: &MergeRevs) -> Bundle {
    let mut redactor = redact.then(|| {
        let mut texts: Vec<&str> = Vec::new();
        for i in inputs {
            texts.extend([i.base.as_str(), i.ours.as_str(), i.theirs.as_str()]);
            texts.extend(i.committed.as_deref());
        }
        Redactor::new(&texts)
    });
    let mut parts: Vec<FileBundle> = inputs
        .iter()
        .map(|i| build_bundle(i, redactor.as_mut(), merge))
        .collect();
    let redaction_changed_outcome = parts.iter().any(|p| p.redaction_changed_outcome);
    if parts.len() == 1 {
        let part = parts.remove(0);
        let mut files = part.files;
        files.push(("report.json".to_string(), pretty(&part.manifest)));
        return Bundle {
            files,
            redaction_changed_outcome,
        };
    }
    let width = parts.len().to_string().len();
    let mut files = Vec::new();
    let mut listed = Vec::with_capacity(parts.len());
    for (n, part) in parts.into_iter().enumerate() {
        let dir = format!("{:0width$}", n + 1);
        let m = &part.manifest;
        listed.push(json!({
            "dir": dir,
            "path": m["path"],
            "language": m["language"],
            "yonk": m["yonk"],
            "git_conflicts": m["git"]["conflicts"],
            "redaction_preserved_outcome": m["redaction_preserved_outcome"],
        }));
        for (name, contents) in part.files {
            files.push((format!("{dir}/{name}"), contents));
        }
        files.push((format!("{dir}/report.json"), pretty(&part.manifest)));
    }
    let manifest = json!({
        "yonk_version": env!("CARGO_PKG_VERSION"),
        "git_version": git_version(),
        "redacted": redact,
        "merge": merge_json(merge),
        "files": listed,
    });
    files.push(("report.json".to_string(), pretty(&manifest)));
    Bundle {
        files,
        redaction_changed_outcome,
    }
}

fn pretty(v: &serde_json::Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

fn merge_json(merge: &MergeRevs) -> serde_json::Value {
    json!({
        "commit": merge.commit,
        "source": if merge.commit.is_some() { "commit" } else { "merge in progress (worktree)" },
        "ours": merge.ours,
        "theirs": merge.theirs,
        "base": merge.base,
    })
}

fn build_bundle(input: &Inputs, redactor: Option<&mut Redactor>, merge: &MergeRevs) -> FileBundle {
    let orig_path = Path::new(&input.path);
    let original = yonk_merge(orig_path, &input.base, &input.ours, &input.theirs);
    let redact = redactor.is_some();

    let (path, base, ours, theirs, committed, outcome) = if let Some(r) = redactor {
        let (b, o, t) = (
            r.redact(&input.base),
            r.redact(&input.ours),
            r.redact(&input.theirs),
        );
        let c = input.committed.as_deref().map(|c| r.redact(c));
        let path = redacted_path(orig_path, &b, &o, &t);
        let report = yonk_merge(Path::new(&path), &b, &o, &t);
        (path, b, o, t, c, report)
    } else {
        let report = yonk_merge(orig_path, &input.base, &input.ours, &input.theirs);
        (
            input.path.clone(),
            input.base.clone(),
            input.ours.clone(),
            input.theirs.clone(),
            input.committed.clone(),
            report,
        )
    };
    let preserved = original.strategy == outcome.strategy
        && original.outcome.conflicts() == outcome.outcome.conflicts();

    let ext = Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.len() <= 16 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let name = |stem: &str| format!("{stem}{ext}");
    let git_result = git_merge_file(&base, &ours, &theirs);

    let mut files = vec![
        (name("base"), base.clone()),
        (name("ours"), ours.clone()),
        (name("theirs"), theirs.clone()),
        (name("yonk-result"), outcome.outcome.text().to_string()),
    ];
    let git_json = match &git_result {
        Ok((text, conflicts)) => {
            files.push((name("git-result"), text.clone()));
            json!({ "file": name("git-result"), "conflicts": conflicts })
        }
        Err(e) => json!({ "error": format!("{e:#}") }),
    };
    if let Some(c) = &committed {
        files.push((name("committed"), c.clone()));
    }
    let manifest = json!({
        "yonk_version": env!("CARGO_PKG_VERSION"),
        "git_version": git_version(),
        "path": path,
        "language": Language::from_path(Path::new(&path)).map(Language::name),
        "redacted": redact,
        "merge": merge_json(merge),
        "present": {
            "base": input.present[0],
            "ours": input.present[1],
            "theirs": input.present[2],
            "committed": committed.is_some(),
        },
        "yonk": {
            "file": name("yonk-result"),
            "strategy": strategy_name(outcome.strategy),
            "conflicts": outcome.outcome.conflicts(),
            "clean": matches!(outcome.outcome, MergeOutcome::Clean(_)),
        },
        "git": git_json,
        "committed": committed.as_ref().map(|_| name("committed")),
        "redaction_preserved_outcome": if redact { Some(preserved) } else { None },
        "repro": format!(
            "yonk merge --output out{ext} {} {} {} {path}",
            name("base"), name("ours"), name("theirs")
        ),
    });
    FileBundle {
        files,
        manifest,
        redaction_changed_outcome: redact && !preserved,
    }
}

/// The path to record for a redacted bundle: `file.<ext>` when that merges
/// the redacted inputs exactly as the real file name does (same language,
/// same structured format), else the real file name without its directories.
fn redacted_path(orig: &Path, b: &str, o: &str, t: &str) -> String {
    let base_name = orig
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let generic = match orig.extension().and_then(|e| e.to_str()) {
        Some(ext) => format!("file.{ext}"),
        None => "file".to_string(),
    };
    if generic == base_name {
        return generic;
    }
    let same_language =
        Language::from_path(Path::new(&generic)) == Language::from_path(Path::new(&base_name));
    if same_language {
        let a = yonk_merge(Path::new(&generic), b, o, t);
        let z = yonk_merge(Path::new(&base_name), b, o, t);
        if a.strategy == z.strategy && a.outcome == z.outcome {
            return generic;
        }
    }
    base_name
}

/// `yonk merge` on the inputs, with the driver's defaults: entity merge, the
/// whole-file line merge (histogram, like `git merge`) as the fallback.
fn yonk_merge(path: &Path, b: &str, o: &str, t: &str) -> MergeReport {
    let opts = MergeOptions {
        line: line::MergeOptions {
            diff_algorithm: line::DiffAlgorithm::Histogram,
            ..Default::default()
        },
        ..MergeOptions::default()
    };
    match merge_files_report(path, b, o, t, &opts) {
        Ok(mut report) => {
            if let MergeOutcome::Conflict { conflicts, .. } = &mut report.outcome {
                *conflicts = (*conflicts).max(1);
            }
            report
        }
        Err(MergeError::NotImplemented) => {
            let merged = line::merge_lines_with_options(b, o, t, &Default::default(), &opts.line);
            let conflicts = merged.conflicts;
            let outcome = if conflicts == 0 {
                MergeOutcome::Clean(merged.text)
            } else {
                MergeOutcome::Conflict {
                    merged: merged.text,
                    conflicts,
                }
            };
            MergeReport {
                outcome,
                strategy: MergeStrategy::Line(FallbackReason::ParseError),
                entities: None,
                import_sets: 0,
                line_conflicts: Some(conflicts),
                breaks: 0,
                refused_clean: false,
                config_clash: None,
                config_break: None,
            }
        }
    }
}

// ---------------------------------------------------------------- redaction

/// Words kept as they are: keywords and builtins of the entity-level
/// languages (TypeScript/JavaScript, Python, Go, Java). Replacing them would
/// change how a file parses.
const KEEP: &[&str] = &[
    // TypeScript / JavaScript
    "abstract",
    "any",
    "as",
    "async",
    "await",
    "bigint",
    "boolean",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "constructor",
    "continue",
    "debugger",
    "declare",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "function",
    "get",
    "if",
    "implements",
    "import",
    "in",
    "infer",
    "instanceof",
    "interface",
    "is",
    "keyof",
    "let",
    "module",
    "namespace",
    "never",
    "new",
    "null",
    "number",
    "object",
    "of",
    "package",
    "private",
    "protected",
    "public",
    "readonly",
    "require",
    "return",
    "satisfies",
    "set",
    "static",
    "string",
    "super",
    "switch",
    "symbol",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "typeof",
    "undefined",
    "unique",
    "unknown",
    "var",
    "void",
    "while",
    "with",
    "yield",
    // Python
    "False",
    "None",
    "True",
    "and",
    "assert",
    "bool",
    "bytes",
    "cls",
    "def",
    "del",
    "dict",
    "elif",
    "except",
    "float",
    "global",
    "int",
    "lambda",
    "list",
    "match",
    "nonlocal",
    "not",
    "or",
    "pass",
    "print",
    "property",
    "raise",
    "self",
    "str",
    "tuple",
    "classmethod",
    "staticmethod",
    "Exception",
    // Go
    "append",
    "byte",
    "cap",
    "chan",
    "close",
    "comparable",
    "complex128",
    "complex64",
    "copy",
    "defer",
    "error",
    "fallthrough",
    "float32",
    "float64",
    "func",
    "go",
    "goto",
    "int16",
    "int32",
    "int64",
    "int8",
    "iota",
    "len",
    "make",
    "map",
    "nil",
    "panic",
    "println",
    "range",
    "recover",
    "rune",
    "select",
    "struct",
    "uint",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uintptr",
    // Java
    "char",
    "double",
    "final",
    "long",
    "native",
    "permits",
    "record",
    "sealed",
    "short",
    "strictfp",
    "synchronized",
    "throws",
    "transient",
    "volatile",
];

/// Python string prefixes (`f"..."`, `rb'...'`): kept when a quote follows.
const STRING_PREFIXES: &[&str] = &[
    "b", "br", "f", "fr", "r", "rb", "rf", "u", "B", "BR", "Br", "bR", "F", "FR", "Fr", "fR", "R",
    "RB", "Rb", "rB", "RF", "Rf", "rF", "U",
];

fn is_word_char(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// One piece of text: a run of word characters, or anything else.
enum Piece<'a> {
    Word(&'a str),
    Other(&'a str),
}

/// Splits `text` into words and the rest. A word right after a backslash
/// is split after its escape letter (and the hex digits of `\x`, `\u`,
/// `\U`), so `"\nname"` keeps its `\n` and only `name` is a word.
fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < text.len() {
        let rest = &text[i..];
        let first = rest.chars().next().unwrap_or(' ');
        let len = if is_word_char(first) {
            rest.find(|c: char| !is_word_char(c)).unwrap_or(rest.len())
        } else {
            first.len_utf8()
        };
        if !is_word_char(first) {
            out.push(Piece::Other(&rest[..len]));
            i += len;
            continue;
        }
        let word = &rest[..len];
        if i > 0 && bytes[i - 1] == b'\\' {
            let esc = word.chars().next().map_or(0, char::len_utf8);
            let hex = match &word[..esc] {
                "x" => 2,
                "u" => 4,
                "U" => 8,
                _ => 0,
            };
            let keep = esc
                + word[esc..]
                    .chars()
                    .take(hex)
                    .take_while(char::is_ascii_hexdigit)
                    .count();
            out.push(Piece::Other(&word[..keep]));
            if keep < word.len() {
                out.push(Piece::Word(&word[keep..]));
            }
        } else {
            out.push(Piece::Word(word));
        }
        i += len;
    }
    out
}

/// Replaces words with stable placeholders, the same across every text
/// redacted by one `Redactor`. The mapping is one-to-one, and a placeholder
/// never equals a word of the inputs, so equal lines stay equal and
/// different lines stay different.
pub(crate) struct Redactor {
    map: HashMap<String, String>,
    /// Every word of the inputs: placeholders must avoid them.
    taken: HashSet<String>,
    next: usize,
}

impl Redactor {
    /// A redactor for these texts (all the texts it will be asked to redact).
    pub(crate) fn new(texts: &[&str]) -> Self {
        let mut taken = HashSet::new();
        for t in texts {
            for p in pieces(t) {
                if let Piece::Word(w) = p {
                    taken.insert(w.to_string());
                }
            }
        }
        Self {
            map: HashMap::new(),
            taken,
            next: 0,
        }
    }

    pub(crate) fn redact(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut pieces = pieces(text).into_iter().peekable();
        while let Some(p) = pieces.next() {
            match p {
                Piece::Other(s) => out.push_str(s),
                Piece::Word(w) => {
                    let before_quote = matches!(
                        pieces.peek(),
                        Some(Piece::Other(q)) if *q == "\"" || *q == "'"
                    );
                    if keep(w) || (before_quote && STRING_PREFIXES.contains(&w)) {
                        out.push_str(w);
                    } else {
                        out.push_str(self.placeholder(w));
                    }
                }
            }
        }
        out
    }

    fn placeholder(&mut self, word: &str) -> &str {
        if !self.map.contains_key(word) {
            let underscores = word.len() - word.trim_start_matches('_').len();
            let upper = word[underscores..]
                .chars()
                .next()
                .is_some_and(char::is_uppercase);
            let stem = if upper { "Id" } else { "id" };
            let candidate = loop {
                self.next += 1;
                let c = format!("{}{stem}{}", &word[..underscores], self.next);
                if !self.taken.contains(&c) {
                    break c;
                }
            };
            self.taken.insert(candidate.clone());
            self.map.insert(word.to_string(), candidate);
        }
        self.map.get(word).map_or("", String::as_str)
    }
}

/// Whether a word is kept: keywords, `__dunder__` names, all-underscore
/// names, and numbers (digit-led words shorter than 8 characters, or with
/// no letters; longer ones with letters may be hashes or keys).
fn keep(w: &str) -> bool {
    if KEEP.contains(&w) || w.chars().all(|c| c == '_') {
        return true;
    }
    if w.len() > 4 && w.starts_with("__") && w.ends_with("__") {
        return true;
    }
    if w.starts_with(|c: char| c.is_ascii_digit()) {
        return w.len() < 8 || !w.chars().any(char::is_alphabetic);
    }
    false
}

// ---------------------------------------------------------------------- git

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `git <args>` in `dir`, its stdout untrimmed (for `-z` lists).
fn git_raw(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_ok(dir: &Path, args: &[&str]) -> Option<String> {
    git(dir, args).ok().filter(|s| !s.is_empty())
}

/// `path` (relative to `cwd`, or absolute) as a `/`-separated path in the
/// repo at `top`.
fn repo_path(cwd: &Path, top: &Path, path: &Path) -> Result<String> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    // Compare canonical forms (symlinked temp dirs, `..`), but don't require
    // the file to exist: it may be deleted in the working tree.
    let top = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
    let abs = match (abs.parent(), abs.file_name()) {
        (Some(dir), Some(name)) => dir
            .canonicalize()
            .map(|d| d.join(name))
            .unwrap_or_else(|_| abs.clone()),
        _ => abs.clone(),
    };
    let rel = abs
        .strip_prefix(&top)
        .with_context(|| format!("{} is outside the repository", path.display()))?;
    let mut parts: Vec<String> = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
            Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        bail!("{} is not a file in the repository", path.display());
    }
    Ok(parts.join("/"))
}

fn find_merge(top: &Path, rev: Option<&str>) -> Result<MergeRevs> {
    let in_progress = rev.is_none()
        && git_ok(top, &["rev-parse", "-q", "--verify", "MERGE_HEAD^{commit}"]).is_some();
    let (commit, ours, theirs) = if in_progress {
        let ours = git(top, &["rev-parse", "--verify", "HEAD^{commit}"])?;
        let theirs = git(top, &["rev-parse", "--verify", "MERGE_HEAD^{commit}"])?;
        (None, ours, theirs)
    } else {
        let rev = rev.unwrap_or("HEAD");
        let spec = format!("{rev}^{{commit}}");
        let commit = git(top, &["rev-parse", "--verify", "--end-of-options", &spec])
            .with_context(|| format!("{rev} is not a commit"))?;
        let parents = git(top, &["rev-list", "--parents", "-n", "1", &commit])?;
        let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
        let [ours, theirs, ..] = parents[..] else {
            bail!(
                "{rev} is not a merge commit; pass --merge <sha>, or run during a merge \
                 (while MERGE_HEAD exists)"
            );
        };
        (Some(commit.clone()), ours.to_string(), theirs.to_string())
    };
    let base = git_ok(top, &["merge-base", &ours, &theirs]);
    Ok(MergeRevs {
        commit,
        ours,
        theirs,
        base,
    })
}

/// The file at `rev:path`, or `None` when it is not there.
fn read_blob(top: &Path, rev: &str, path: &str) -> Result<Option<String>> {
    let spec = format!("{rev}:{path}");
    let out = Command::new("git")
        .arg("-C")
        .arg(top)
        .args(["cat-file", "blob", &spec])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .context("running git")?;
    if !out.status.success() {
        return Ok(None);
    }
    text(out.stdout, &spec).map(Some)
}

fn text(bytes: Vec<u8>, what: &str) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{what} is not UTF-8 text"))
}

fn git_version() -> Option<String> {
    let out = Command::new("git")
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !v.is_empty()).then_some(v)
}

/// `git merge-file -p` on the three texts: the merged text and its conflict
/// count.
fn git_merge_file(base: &str, ours: &str, theirs: &str) -> Result<(String, usize)> {
    let dir = std::env::temp_dir().join(format!(
        "yonk-report-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir).context("creating a temp dir")?;
    let result = (|| {
        let paths = [("ours", ours), ("base", base), ("theirs", theirs)].map(|(n, t)| {
            let p = dir.join(n);
            std::fs::write(&p, t).map(|()| p)
        });
        let [Ok(o), Ok(b), Ok(t)] = paths else {
            bail!("writing temp files");
        };
        let out = Command::new("git")
            .args([
                "merge-file",
                "-p",
                "-L",
                "ours",
                "-L",
                "base",
                "-L",
                "theirs",
            ])
            .arg(&o)
            .arg(&b)
            .arg(&t)
            .stdin(Stdio::null())
            .output()
            .context("running git merge-file")?;
        // Exit code: the number of conflicts (capped at 127), or 255 on error.
        match out.status.code() {
            Some(n) if (0..=127).contains(&n) => Ok((
                String::from_utf8_lossy(&out.stdout).into_owned(),
                usize::try_from(n).unwrap_or(0),
            )),
            _ => bail!(
                "git merge-file failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

// ------------------------------------------------------------------- output

fn write_bundle(out: &Path, bundle: &Bundle) -> Result<()> {
    let name = out.to_string_lossy();
    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        let tar = tar_archive(&bundle.files)?;
        let file =
            std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
        let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        gz.write_all(&tar)
            .and_then(|()| gz.finish().map(drop))
            .with_context(|| format!("writing {}", out.display()))?;
    } else {
        std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
        for (name, contents) in &bundle.files {
            let p = out.join(name);
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("creating {}", dir.display()))?;
            }
            std::fs::write(&p, contents).with_context(|| format!("writing {}", p.display()))?;
        }
    }
    Ok(())
}

/// A ustar archive of `files` under `yonk-report/`, with fixed metadata
/// (mode 0644, mtime 0) so the same inputs give the same bytes.
fn tar_archive(files: &[(String, String)]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend_from_slice(&tar_header(&format!("{BUNDLE_DIR}/"), 0, b'5')?);
    let mut dirs = HashSet::new();
    for (name, contents) in files {
        if let Some((dir, _)) = name.rsplit_once('/') {
            if dirs.insert(dir) {
                out.extend_from_slice(&tar_header(&format!("{BUNDLE_DIR}/{dir}/"), 0, b'5')?);
            }
        }
        let path = format!("{BUNDLE_DIR}/{name}");
        out.extend_from_slice(&tar_header(&path, contents.len(), b'0')?);
        out.extend_from_slice(contents.as_bytes());
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    // End of archive: two zero blocks.
    out.resize(out.len() + 1024, 0);
    Ok(out)
}

fn tar_header(path: &str, size: usize, kind: u8) -> Result<[u8; 512]> {
    let mut h = [0u8; 512];
    if path.len() >= 100 {
        bail!("archive entry name too long: {path}");
    }
    let octal = |h: &mut [u8; 512], at: usize, width: usize, value: u64| {
        let s = format!("{value:0w$o}", w = width - 1);
        h[at..at + width - 1].copy_from_slice(s.as_bytes());
    };
    h[..path.len()].copy_from_slice(path.as_bytes());
    let mode = if kind == b'5' { 0o755 } else { 0o644 };
    octal(&mut h, 100, 8, mode);
    octal(&mut h, 108, 8, 0);
    octal(&mut h, 116, 8, 0);
    octal(&mut h, 124, 12, size as u64);
    octal(&mut h, 136, 12, 0);
    h[156] = kind;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    // The checksum is computed with its own field as spaces.
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redact_all(texts: &[&str]) -> Vec<String> {
        let mut r = Redactor::new(texts);
        texts.iter().map(|t| r.redact(t)).collect()
    }

    #[test]
    fn redaction_replaces_names_strings_and_comments() {
        let src = "def charge_card(customer):\n    # bill the Acme account\n    return api.post(\"https://acme.example/pay\", customer)\n";
        let out = &redact_all(&[src])[0];
        for secret in [
            "charge_card",
            "customer",
            "Acme",
            "acme",
            "bill",
            "pay",
            "api",
        ] {
            assert!(!out.contains(secret), "{secret} leaked: {out}");
        }
        assert!(out.starts_with("def id"), "{out}");
        assert!(out.contains("    return "), "{out}");
        assert_eq!(out.lines().count(), src.lines().count());
    }

    #[test]
    fn redaction_is_stable_across_texts() {
        let out = redact_all(&["foo(bar)\n", "bar = foo\n"]);
        let a: Vec<&str> = out[0].split(['(', ')', '\n']).collect();
        let b: Vec<&str> = out[1]
            .split([' ', '=', '\n'])
            .filter(|s| !s.is_empty())
            .collect();
        assert_eq!(a[0], b[1], "{out:?}");
        assert_eq!(a[1], b[0], "{out:?}");
        assert_ne!(a[0], a[1]);
    }

    #[test]
    fn redaction_keeps_what_parsing_needs() {
        let cases = [
            // (input, kept substrings)
            (
                "class Foo:\n    def __init__(self): pass\n",
                vec!["class Id", "def __init__(self): pass"],
            ),
            ("x = f\"{y}\" + rb'z'\n", vec!["= f\"{", "+ rb'"]),
            (
                "s := \"a\\n\\tb\\u00e9\\x41c\"\n",
                vec!["\\n", "\\t", "\\u00e9", "\\x41"],
            ),
            ("const n = 42 + 0x1F;\n", vec!["const ", " = 42 + 0x1F;"]),
            (
                "func (s *Server) Run() error {\n\treturn nil\n}\n",
                vec!["func (", " *Id", ") Id", "() error {", "\treturn nil"],
            ),
        ];
        for (src, kept) in cases {
            let out = &redact_all(&[src])[0];
            for k in kept {
                assert!(out.contains(k), "{k:?} missing in {out:?} (from {src:?})");
            }
        }
    }

    #[test]
    fn redaction_maps_long_hex_and_avoids_existing_words() {
        let src = "key = \"9f8e7d6c5b4a3f2e1d\"\nid1 = id2\n";
        let out = &redact_all(&[src])[0];
        assert!(!out.contains("9f8e7d6c5b4a3f2e1d"), "{out}");
        // `id1`, `id2` are words of the input, so no placeholder may equal them.
        let words: Vec<&str> = out
            .split(|c: char| !is_word_char(c))
            .filter(|w| !w.is_empty())
            .collect();
        assert!(!words.contains(&"id1") && !words.contains(&"id2"), "{out}");
        let distinct: HashSet<&str> = words.iter().copied().collect();
        assert_eq!(
            distinct.len(),
            4,
            "one placeholder per distinct word: {out}"
        );
    }

    #[test]
    fn redaction_keeps_lines_equal_and_distinct() {
        let lines = ["a = b", "a = c", "b = a", "a = b", "_a = __b__", "A = b"];
        let text = lines.join("\n");
        let out = &redact_all(&[&text])[0];
        let red: Vec<&str> = out.lines().collect();
        for i in 0..lines.len() {
            for j in 0..lines.len() {
                assert_eq!(lines[i] == lines[j], red[i] == red[j], "{i} {j}: {red:?}");
            }
        }
        assert!(red[4].starts_with("_id"), "{red:?}");
        assert!(red[5].starts_with("Id"), "{red:?}");
    }

    #[test]
    fn tar_headers_are_valid_ustar() {
        let tar = tar_archive(&[("a.txt".into(), "hello".into())]).unwrap();
        assert_eq!(tar.len() % 512, 0);
        let h = &tar[512..1024];
        assert_eq!(&h[..17], b"yonk-report/a.txt");
        assert_eq!(&h[257..262], b"ustar");
        let stored = u32::from_str_radix(std::str::from_utf8(&h[148..154]).unwrap(), 8).unwrap();
        let mut copy = h.to_vec();
        copy[148..156].copy_from_slice(b"        ");
        assert_eq!(stored, copy.iter().map(|&b| u32::from(b)).sum::<u32>());
        assert_eq!(&tar[1024..1029], b"hello");
        assert!(tar_header(&"x".repeat(120), 0, b'0').is_err());
    }
}
