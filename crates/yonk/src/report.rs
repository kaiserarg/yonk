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
/// same structured format), else the real file name without its directories,
/// with every word that the merge does not depend on replaced by `file`
/// (`requirements-acme.txt` becomes `requirements-file.txt`).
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
    let real = yonk_merge(Path::new(&base_name), b, o, t);
    let same = |name: &str| {
        Language::from_path(Path::new(name)) == Language::from_path(Path::new(&base_name)) && {
            let r = yonk_merge(Path::new(name), b, o, t);
            r.strategy == real.strategy && r.outcome == real.outcome
        }
    };
    if same(&generic) {
        return generic;
    }
    let mut parts: Vec<&str> = pieces(&base_name)
        .into_iter()
        .map(|p| match p {
            Piece::Word(s) | Piece::Other(s) => s,
        })
        .collect();
    for i in 0..parts.len() {
        if parts[i].starts_with(is_word_char) {
            let word = std::mem::replace(&mut parts[i], "file");
            if !same(&parts.concat()) {
                parts[i] = word;
            }
        }
    }
    parts.concat()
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
                git_text_taken: false,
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
    "override",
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
    // Go (`init` may be declared more than once, unlike any other function)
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
    "init",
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

/// The `__dunder__` names of the languages themselves. Any other name in
/// double underscores is the user's own, and is redacted.
#[rustfmt::skip]
const DUNDERS: &[&str] = &[
    "__abs__", "__add__", "__aenter__", "__aexit__", "__aiter__", "__all__", "__and__",
    "__anext__", "__annotations__", "__await__", "__bases__", "__bool__", "__bytes__",
    "__call__", "__cause__", "__ceil__", "__class__", "__class_getitem__", "__closure__",
    "__code__", "__complex__", "__contains__", "__context__", "__copy__", "__debug__",
    "__deepcopy__", "__defaults__", "__del__", "__delattr__", "__delete__", "__delitem__",
    "__dict__", "__dir__", "__divmod__", "__doc__", "__enter__", "__eq__", "__exit__",
    "__file__", "__float__", "__floor__", "__floordiv__", "__format__", "__func__",
    "__future__", "__ge__", "__get__", "__getattr__", "__getattribute__", "__getitem__",
    "__getnewargs__", "__getstate__", "__globals__", "__gt__", "__hash__", "__iadd__",
    "__iand__", "__ifloordiv__", "__ilshift__", "__imatmul__", "__imod__", "__import__",
    "__imul__", "__index__", "__init__", "__init_subclass__", "__instancecheck__", "__int__",
    "__invert__", "__ior__", "__ipow__", "__irshift__", "__isub__", "__iter__",
    "__itruediv__", "__ixor__", "__kwdefaults__", "__le__", "__len__", "__length_hint__",
    "__lshift__", "__lt__", "__main__", "__match_args__", "__matmul__", "__missing__",
    "__mod__", "__module__", "__mro__", "__mro_entries__", "__mul__", "__name__", "__ne__",
    "__neg__", "__new__", "__next__", "__or__", "__package__", "__path__", "__pos__",
    "__post_init__", "__pow__", "__prepare__", "__proto__", "__qualname__", "__radd__",
    "__rand__", "__rdivmod__", "__reduce__", "__reduce_ex__", "__repr__", "__reversed__",
    "__rfloordiv__", "__rlshift__", "__rmatmul__", "__rmod__", "__rmul__", "__ror__",
    "__round__", "__rpow__", "__rrshift__", "__rshift__", "__rsub__", "__rtruediv__",
    "__rxor__", "__self__", "__set__", "__set_name__", "__setattr__", "__setitem__",
    "__setstate__", "__sizeof__", "__slots__", "__spec__", "__str__", "__sub__",
    "__subclasscheck__", "__subclasshook__", "__traceback__", "__truediv__", "__trunc__",
    "__version__", "__weakref__", "__wrapped__", "__xor__",
];

/// What may follow the digits of a number: the literal suffixes of the
/// supported languages.
#[rustfmt::skip]
const NUMBER_SUFFIXES: &[&str] = &[
    "", "n", "j", "J", "l", "L", "f", "F", "d", "D", "i", "u", "U", "i8", "i16", "i32", "i64",
    "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64",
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
/// `\U`, or the octal digits of `\033`), so `"\nname"` keeps its `\n` and
/// only `name` is a word. A backslash that is itself escaped starts no
/// escape: in `"\\name"` all of `name` is the word.
fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let mut i = 0;
    // Whether the text so far ends in an odd number of backslashes.
    let mut escaped = false;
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
            escaped = first == '\\' && !escaped;
            i += len;
            continue;
        }
        let word = &rest[..len];
        if std::mem::take(&mut escaped) {
            let esc = word.chars().next().map_or(0, char::len_utf8);
            let (digits, radix) = match &word[..esc] {
                "x" => (2, 16),
                "u" => (4, 16),
                "U" => (8, 16),
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" => (2, 8),
                _ => (0, 16),
            };
            let keep = esc
                + word[esc..]
                    .chars()
                    .take(digits)
                    .take_while(|c| c.is_digit(radix))
                    .count();
            out.push(Piece::Other(&word[..keep]));
            if keep < word.len() {
                out.push(Piece::Word(&word[keep..]));
            }
        } else {
            out.push(Piece::Word(word));
        }
        i += len;
        // `\u{1f600}`: the braces hold the digits of the escape.
        if word == "u" && matches!(out.last(), Some(Piece::Other("u"))) {
            let code = text[i..].strip_prefix('{').and_then(|s| s.split_once('}'));
            if let Some((code, _)) = code {
                if (1..=6).contains(&code.len()) && code.chars().all(|c| c.is_ascii_hexdigit()) {
                    let end = i + code.len() + 2;
                    out.push(Piece::Other(&text[i..end]));
                    i = end;
                }
            }
        }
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
            let first = word[underscores..].chars().next();
            let stem = if first.is_some_and(char::is_uppercase) {
                "Id"
            } else {
                "id"
            };
            // `1name` is no name: it lexes as a number, then a name.
            let digit = match first {
                Some(d) if d.is_ascii_digit() && underscores == 0 && !is_number(word) => &word[..1],
                _ => "",
            };
            let candidate = loop {
                self.next += 1;
                let c = format!("{}{digit}{stem}{}", &word[..underscores], self.next);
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

/// Whether a word is kept: keywords, the languages' own `__dunder__` names
/// ([`DUNDERS`]), all-underscore names, and numbers (digits only, or number
/// literals shorter than 8 characters; longer ones with letters may be
/// hashes or keys). A digit-led word that is no literal (`2fast`) may hold a
/// name, so it is replaced.
fn keep(w: &str) -> bool {
    if KEEP.contains(&w) || DUNDERS.contains(&w) || w.chars().all(|c| c == '_') {
        return true;
    }
    w.starts_with(|c: char| c.is_ascii_digit())
        && (!w.chars().any(char::is_alphabetic) || (w.len() < 8 && is_number(w)))
}

/// Whether a word is a number literal, or the part of one before a `.` or an
/// exponent's sign (`1e` in `1e-5`): prefixed or decimal digits, `_`
/// between them, an exponent, a suffix ([`NUMBER_SUFFIXES`]).
fn is_number(w: &str) -> bool {
    fn digits(s: &str, radix: u32) -> &str {
        s.trim_start_matches(|c: char| c == '_' || c.is_digit(radix))
    }
    let suffix = |s: &str| NUMBER_SUFFIXES.contains(&s);
    for (prefixes, radix) in [(["0x", "0X"], 16), (["0b", "0B"], 2), (["0o", "0O"], 8)] {
        if let Some(rest) = prefixes.iter().find_map(|p| w.strip_prefix(p)) {
            let end = digits(rest, radix);
            return end.len() < rest.len() && suffix(end);
        }
    }
    if !w.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let end = digits(w, 10);
    suffix(end)
        || end
            .strip_prefix(['e', 'E'])
            .is_some_and(|exp| suffix(digits(exp, 10)))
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

/// The bundle of generated merges leaks no name, string, comment or path,
/// and merges like the original.
#[cfg(test)]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// At least 256 cases; a larger `PROPTEST_CASES` raises it.
    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// The private words. All hold `zq` in some case, which nothing else in
    /// a bundle does, and none is a prefix or suffix of another.
    const MARKERS: [&str; 8] = [
        "zqfig",
        "zqoak",
        "Zqmaple",
        "ZQ_FALCON",
        "_zqcobalt",
        "zqna\u{ef}ve",
        "Zq\u{e9}b\u{e8}ne",
        "zqTopaz",
    ];

    /// Escapes valid in the strings of all three languages.
    const ESCAPES: [&str; 6] = ["\\n", "\\t", "\\\\", "\\x41", "\\u00e9", "\\101"];

    /// Words that look like placeholders: no placeholder may equal them.
    const DECOYS: [&str; 4] = ["id1", "Id2", "_id3", "1id4"];

    const JUNK: [&str; 7] = [
        "}}} \"zqoak",
        "<<<<<<< zqfig",
        "\0 zqTopaz \0",
        "\u{1f600}zqoak\u{1f600}",
        "1zqfig 0xzqfig 1e5zqoak",
        "\\zqx41 \\\\\\\\zqfig \\u{zqoak} \\u{1f600}zqoak",
        "''' `${zqfig",
    ];

    /// A marker as it stands in a string or comment.
    fn phrase() -> impl Strategy<Value = String> {
        let marker = || select(&MARKERS[..]);
        prop_oneof![
            3 => marker().prop_map(str::to_string),
            2 => marker().prop_map(|m| format!("{m}2")),
            2 => marker().prop_map(|m| format!("1{m}")),
            2 => marker().prop_map(|m| format!("__{m}__")),
            4 => (select(&ESCAPES[..]), marker()).prop_map(|(e, m)| format!("{e}{m}")),
            1 => (select(&DECOYS[..]), marker()).prop_map(|(d, m)| format!("{d} {m}")),
        ]
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Lang {
        Ts,
        Py,
        Go,
    }

    #[derive(Debug, Clone, Copy)]
    enum Kind {
        Function,
        Constant,
        Class,
        /// Go's `func init()`, which a file may repeat; a function elsewhere.
        Init,
    }

    /// Which variant of an item base, ours and theirs hold, if any.
    type Versions = [Option<u8>; 3];

    fn edits() -> impl Strategy<Value = Versions> {
        let kept = (0u8..4).prop_flat_map(|base| {
            let side =
                prop_oneof![5 => Just(Some(base)), 1 => Just(None), 2 => (0u8..4).prop_map(Some)];
            (Just(Some(base)), side.clone(), side)
        });
        let add = || prop::option::of(0u8..4);
        prop_oneof![5 => kept, 1 => (Just(None), add(), add())].prop_map(|(b, o, t)| [b, o, t])
    }

    #[derive(Debug, Clone)]
    struct Item {
        kind: Kind,
        versions: Versions,
        /// The words of each variant.
        phrases: Vec<String>,
    }

    fn item() -> impl Strategy<Value = Item> {
        (
            select(&[Kind::Function, Kind::Constant, Kind::Class, Kind::Init][..]),
            edits(),
            prop::collection::vec(phrase(), 4),
        )
            .prop_map(|(kind, versions, phrases)| Item {
                kind,
                versions,
                phrases,
            })
    }

    impl Item {
        fn render(&self, lang: Lang, name: &str, v: u8) -> String {
            let (s, c) = (
                &self.phrases[usize::from(v)],
                &self.phrases[usize::from(v + 1) % 4],
            );
            match (lang, self.kind) {
                (Lang::Ts, Kind::Function | Kind::Init) => format!(
                    "// {c}\nexport function {name}(zqArg: string): string {{\n  const zqLocal = \"{s}\";\n  return zqLocal + zqArg + {v};\n}}\n\n"
                ),
                (Lang::Ts, Kind::Constant) => {
                    format!("/* {c} */\nexport const {name} = \"{s}\" + {v};\n\n")
                }
                (Lang::Ts, Kind::Class) => format!(
                    "export class {name} extends ZqBase {{\n  // {c}\n  private zqField = '{s}';\n\n  override zqRun(): number {{\n    return {v};\n  }}\n}}\n\n"
                ),
                (Lang::Py, Kind::Function | Kind::Init) => format!(
                    "def {name}(zqArg):\n    # {c}\n    zqLocal = \"{s}\"\n    return zqLocal, zqArg, {v}\n\n\n"
                ),
                (Lang::Py, Kind::Constant) => format!("# {c}\n{name} = (\"{s}\", {v})\n\n\n"),
                (Lang::Py, Kind::Class) => format!(
                    "class {name}(ZqBase):\n    zqField = '{s}'\n\n    def __init__(self):\n        self.zqRun = {v}  # {c}\n\n\n"
                ),
                (Lang::Go, Kind::Function) => format!(
                    "// {c}\nfunc {name}(zqArg string) (string, int) {{\n\tzqLocal := \"{s}\"\n\treturn zqLocal + zqArg, {v}\n}}\n\n"
                ),
                (Lang::Go, Kind::Init) => {
                    format!("func init() {{\n\t// {c}\n\t{name}Set(\"{s}\", {v})\n}}\n\n")
                }
                (Lang::Go, Kind::Constant) => {
                    format!("// {c}\nvar {name} = zqPair(\"{s}\", {v})\n\n")
                }
                (Lang::Go, Kind::Class) => format!(
                    "type {name} struct {{\n\t// {c}\n\tzqField [{v}]string\n\tZqRun int // {s}\n}}\n\n"
                ),
            }
        }
    }

    #[derive(Debug, Clone)]
    enum Damage {
        /// The version ends here.
        Cut(Index),
        /// This is put before a line.
        Junk(Index, &'static str),
    }

    #[derive(Debug, Clone)]
    struct Source {
        lang: Lang,
        path: usize,
        /// The import of each marker, by position.
        imports: Vec<Versions>,
        /// The name of each item is the marker at its position plus this.
        rotate: usize,
        items: Vec<Item>,
        crlf: bool,
        no_final_newline: [bool; 3],
        no_base: bool,
        committed: Option<usize>,
        damage: Option<(usize, Damage)>,
    }

    fn source() -> impl Strategy<Value = Source> {
        let damage = prop_oneof![
            any::<Index>().prop_map(Damage::Cut),
            (any::<Index>(), select(&JUNK[..])).prop_map(|(at, junk)| Damage::Junk(at, junk)),
        ];
        (
            (select(&[Lang::Ts, Lang::Py, Lang::Go][..]), 0usize..3),
            prop::collection::vec(edits(), 0..3),
            0..MARKERS.len(),
            prop::collection::vec(item(), 2..7),
            prop::bool::weighted(0.15),
            [
                prop::bool::weighted(0.1),
                prop::bool::weighted(0.1),
                prop::bool::weighted(0.1),
            ],
            prop::bool::weighted(0.1),
            prop::option::of(0usize..3),
            prop::option::weighted(0.25, (0usize..3, damage)),
        )
            .prop_map(
                |(
                    (lang, path),
                    imports,
                    rotate,
                    items,
                    crlf,
                    no_final_newline,
                    no_base,
                    committed,
                    damage,
                )| Source {
                    lang,
                    path,
                    imports,
                    rotate,
                    items,
                    crlf,
                    no_final_newline,
                    no_base,
                    committed,
                    damage,
                },
            )
    }

    impl Source {
        fn version(&self, side: usize) -> String {
            if side == 0 && self.no_base {
                return String::new();
            }
            let mut s = match self.lang {
                Lang::Go => "package zqpkg\n\n".to_string(),
                _ => String::new(),
            };
            for (versions, m) in self.imports.iter().zip(MARKERS) {
                let Some(v) = versions[side] else { continue };
                s.push_str(&match self.lang {
                    Lang::Ts => format!("import {{ {m}Lib }} from \"./zqdir{v}/{m}\";\n"),
                    Lang::Py => format!("from zqdir{v}.{m} import {m}Lib\n"),
                    Lang::Go => format!("import {m}Lib \"zqdir{v}/{m}\"\n"),
                });
            }
            s.push('\n');
            for (i, item) in self.items.iter().enumerate() {
                if let Some(v) = item.versions[side] {
                    let name = MARKERS[(i + self.rotate) % MARKERS.len()];
                    s.push_str(&item.render(self.lang, name, v));
                }
            }
            s.truncate(s.trim_end().len());
            if !self.no_final_newline[side] {
                s.push('\n');
            }
            match &self.damage {
                Some((at, Damage::Cut(to))) if *at == side => {
                    let ends: Vec<usize> =
                        s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
                    s.truncate(*to.get(&ends));
                }
                Some((at, Damage::Junk(line, junk))) if *at == side => {
                    let starts: Vec<usize> = std::iter::once(0)
                        .chain(s.match_indices('\n').map(|(i, _)| i + 1))
                        .collect();
                    s.insert_str(*line.get(&starts), &format!("{junk}\n"));
                }
                _ => {}
            }
            if self.crlf {
                s = s.replace('\n', "\r\n");
            }
            s
        }

        fn inputs(&self) -> Inputs {
            let paths = match self.lang {
                Lang::Ts => [
                    "zqdir/Zqmaple/zqfig.test.ts",
                    "zqoak.ts",
                    "zqdir/1zqfig.tsx",
                ],
                Lang::Py => [
                    "zqdir/test_zqoak.py",
                    "__zqfig__.py",
                    "zqna\u{ef}ve/zqfig.py",
                ],
                Lang::Go => ["zqdir/zqoak_test.go", "ZQ_FALCON.go", "zqdir/zqfig2.go"],
            };
            let texts = [0, 1, 2].map(|side| self.version(side));
            let committed = self.committed.map(|i| texts[i].clone());
            let [base, ours, theirs] = texts;
            Inputs {
                path: paths[self.path].to_string(),
                present: [!self.no_base, true, true],
                base,
                ours,
                theirs,
                committed,
            }
        }
    }

    fn revs() -> MergeRevs {
        MergeRevs {
            commit: Some("c".repeat(40)),
            ours: "a".repeat(40),
            theirs: "b".repeat(40),
            base: Some("d".repeat(40)),
        }
    }

    /// The words of a text, without the escapes the generator writes. Kept
    /// apart from [`pieces`], which it checks.
    fn words(text: &str) -> Vec<String> {
        let mut plain = String::new();
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let escape = ESCAPES
                .iter()
                .chain(&["\\u{1f600}"])
                .find(|e| rest.starts_with(**e));
            plain.push(if escape.is_some() { ' ' } else { c });
            rest = &rest[escape.map_or(c.len_utf8(), |e| e.len())..];
        }
        plain
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// Checks a bundle against its inputs; the message says what is wrong.
    fn check(inputs: &[Inputs], bundle: &Bundle) -> std::result::Result<(), String> {
        let secrets: Vec<String> = MARKERS
            .iter()
            .map(|m| m.to_lowercase().chars().skip(1).collect())
            .chain(["zq".to_string()])
            .collect();
        for (name, contents) in &bundle.files {
            for text in [name, contents] {
                let lower = text.to_lowercase();
                if let Some(s) = secrets.iter().find(|s| lower.contains(*s)) {
                    return Err(format!("{s:?} leaked in {name}:\n{contents}"));
                }
            }
        }

        let file = |name: &str| {
            let found = bundle.files.iter().find(|(n, _)| n == name);
            found
                .map(|(_, c)| c.as_str())
                .ok_or(format!("no {name} in the bundle"))
        };
        let mut to: HashMap<String, String> = HashMap::new();
        let mut from: HashMap<String, String> = HashMap::new();
        for (i, input) in inputs.iter().enumerate() {
            let dir = match inputs.len() {
                1 => String::new(),
                _ => format!("{}/", i + 1),
            };
            let ext = input.path.rsplit_once('.').map_or("", |(_, e)| e);
            let versions = [
                ("base", Some(&input.base)),
                ("ours", Some(&input.ours)),
                ("theirs", Some(&input.theirs)),
                ("committed", input.committed.as_ref()),
            ];
            for (stem, original) in versions {
                let Some(original) = original else { continue };
                let redacted = file(&format!("{dir}{stem}.{ext}"))?;
                let lines = |s: &str| (s.matches('\n').count(), s.lines().count());
                if lines(original) != lines(redacted) {
                    return Err(format!("{stem}: line count changed:\n{redacted}"));
                }
                let (a, b) = (words(original), words(redacted));
                if a.len() != b.len() {
                    return Err(format!("{stem}: word count changed:\n{redacted}"));
                }
                for (a, b) in a.into_iter().zip(b) {
                    let was = to.entry(a.clone()).or_insert_with(|| b.clone());
                    if *was != b {
                        return Err(format!("{a} became both {was} and {b}"));
                    }
                    let was = from.entry(b.clone()).or_insert_with(|| a.clone());
                    if *was != a {
                        return Err(format!("{was} and {a} both became {b}"));
                    }
                }
            }
            let report: serde_json::Value =
                serde_json::from_str(file(&format!("{dir}report.json"))?)
                    .map_err(|e| e.to_string())?;
            let original = yonk_merge(
                Path::new(&input.path),
                &input.base,
                &input.ours,
                &input.theirs,
            );
            let clean = matches!(original.outcome, MergeOutcome::Clean(_));
            if report["yonk"]["clean"] != clean {
                return Err(format!(
                    "the original's clean is {clean} ({:?}), the bundle says {}",
                    original.strategy, report["yonk"]
                ));
            }
        }
        if bundle.redaction_changed_outcome {
            return Err("the strategy or the conflict count changed".to_string());
        }
        // A placeholder that is also a word of the inputs is ambiguous.
        match to.iter().find(|(a, b)| a != b && to.contains_key(*b)) {
            Some((a, b)) => Err(format!("{a} became {b}, a word of the inputs")),
            None => Ok(()),
        }
    }

    #[test]
    fn redacted_bundles_leak_nothing_and_merge_alike() {
        let config = config();
        let cases = config.cases;
        let seen: RefCell<BTreeMap<&str, u32>> = RefCell::default();
        let sources = prop_oneof![
            3 => prop::collection::vec(source(), 1),
            1 => prop::collection::vec(source(), 2),
        ];
        TestRunner::new(config)
            .run(&sources, |sources| {
                let inputs: Vec<Inputs> = sources.iter().map(Source::inputs).collect();
                let bundle = build(&inputs, true, &revs());
                prop_assert!(tar_archive(&bundle.files).is_ok());
                if let Err(e) = check(&inputs, &bundle) {
                    return Err(TestCaseError::fail(e));
                }

                let mut hit = HashSet::new();
                for (s, i) in sources.iter().zip(&inputs) {
                    let merged = yonk_merge(Path::new(&i.path), &i.base, &i.ours, &i.theirs);
                    hit.insert(match s.lang {
                        Lang::Ts => "typescript",
                        Lang::Py => "python",
                        Lang::Go => "go",
                    });
                    hit.insert(match merged.outcome {
                        MergeOutcome::Clean(_) => "clean",
                        MergeOutcome::Conflict { .. } => "conflict",
                    });
                    if merged.strategy == MergeStrategy::Entity {
                        hit.insert("entity merge");
                    }
                    if s.damage.is_some() {
                        hit.insert("damaged");
                    }
                    let text = format!("{}{}{}", i.base, i.ours, i.theirs);
                    for m in MARKERS {
                        for (form, word) in [
                            ("digit before", format!("1{m}")),
                            ("digit after", format!("{m}2")),
                            ("underscores", format!("__{m}__")),
                            ("escaped backslash", format!("\\\\{m}")),
                            ("hex escape", format!("\\x41{m}")),
                            ("newline escape", format!("\\n{m}")),
                        ] {
                            if text.contains(&word) {
                                hit.insert(form);
                            }
                        }
                        if !m.is_ascii() && text.contains(m) {
                            hit.insert("non-ASCII");
                        }
                    }
                }
                if sources.len() == 2 {
                    hit.insert("two files");
                }
                for h in hit {
                    *seen.borrow_mut().entry(h).or_default() += 1;
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));

        let seen = seen.into_inner();
        eprintln!("{cases} cases: {seen:?}");
        for what in [
            "typescript",
            "python",
            "go",
            "clean",
            "conflict",
            "entity merge",
            "damaged",
            "two files",
            "digit before",
            "digit after",
            "underscores",
            "escaped backslash",
            "hex escape",
            "newline escape",
            "non-ASCII",
        ] {
            let n = seen.get(what).copied().unwrap_or(0);
            assert!(n >= cases / 10, "{what}: only {n} of {cases} cases");
        }
    }

    fn one_file(path: &str, [base, ours, theirs]: [&str; 3]) -> Inputs {
        Inputs {
            path: path.to_string(),
            present: [true; 3],
            base: base.to_string(),
            ours: ours.to_string(),
            theirs: theirs.to_string(),
            committed: None,
        }
    }

    /// The leak check is not vacuous: it fails on a bundle left as it is.
    #[test]
    fn unredacted_bundles_fail_the_check() {
        let inputs = [one_file("zqdir/a.py", ["zqfig = 1\n"; 3])];
        let bundle = build(&inputs, false, &revs());
        assert!(bundle.files.iter().any(|(_, c)| c.contains("zqfig")));
        let e = check(&inputs, &bundle).unwrap_err();
        assert!(e.contains("leaked"), "{e}");
    }

    /// Shrunk cases of the bugs this property found, or that a review of the
    /// same code did.
    #[test]
    fn redaction_regressions() {
        let ts = "class A {\n  run() {\n    return 1;\n  }\n}\n";
        let ts_ours = ts.replace("run", "override run");
        let ts_theirs = format!("{ts}\nconst zqfig = 1;\n");
        let go = "package p\n\nfunc A() {\n\ta(1)\n}\n\nfunc B() {\n\ta(2)\n}\n";
        let go_ours = go.replace("func A", "func init() {\n\ta(3)\n}\n\nfunc A");
        let go_theirs = format!("{go}\nfunc init() {{\n\ta(4)\n}}\n");
        let cases = [
            ("a user's own dunder", "a.py", ["__zqoak__ = 1\n"; 3]),
            ("a short digit-led name", "a.py", ["a = \"1zqfig\"\n"; 3]),
            (
                "a name after `\\\\`",
                "a.ts",
                ["zqoak = \"\\\\zqoak\";\n"; 3],
            ),
            (
                "a name after an octal escape",
                "a.go",
                ["var zqoak = \"\\101zqoak\"\n"; 3],
            ),
            (
                "a name after `\\u{...}`",
                "a.ts",
                ["zqoak = \"\\u{1f600}zqoak\";\n"; 3],
            ),
            ("`override`", "a.ts", [ts, &ts_ours, &ts_theirs]),
            ("repeated `init`", "a.go", [go, &go_ours, &go_theirs]),
            (
                "a name in a file name the merge depends on",
                "requirements-zqoak.txt",
                ["a==1\n", "a==1\nb==1\n", "a==1\nc==1\n"],
            ),
        ];
        for (what, path, versions) in cases {
            let inputs = [one_file(path, versions)];
            let bundle = build(&inputs, true, &revs());
            let leak = bundle
                .files
                .iter()
                .find(|(n, c)| format!("{n}{c}").contains("qoak") || c.contains("qfig"));
            assert!(leak.is_none(), "{what}: {leak:?}");
            assert!(
                !bundle.redaction_changed_outcome,
                "{what}: merges differently"
            );
            if !path.contains("zqoak") {
                check(&inputs, &bundle).unwrap_or_else(|e| panic!("{what}: {e}"));
            }
        }
    }

    /// Numbers are kept, and nothing else that starts with a digit is.
    #[test]
    fn numbers_are_kept_and_digit_led_names_are_not() {
        for n in [
            "0",
            "42",
            "1_000",
            "0x1F",
            "0b101",
            "0o17",
            "10n",
            "2j",
            "1e5",
            "1e",
            "5E3f",
            "7u8",
            "1L",
            "123456789",
        ] {
            assert!(keep(n), "{n}");
        }
        for w in [
            "1a",
            "2fast",
            "0xzq",
            "0x",
            "0b12",
            "1e5zq",
            "10px",
            "0xdeadbeef",
        ] {
            assert!(!keep(w), "{w}");
        }
        // Still a number, then a name.
        assert_eq!(Redactor::new(&["2fast"]).redact("2fast"), "2id1");
        // The digits of an escape stay, so the string stays valid.
        for s in ["\"\\u{beef}\"", "\"\\u{1F600}\"", "\"\\033\""] {
            assert_eq!(Redactor::new(&[s]).redact(s), s);
        }
    }
}
