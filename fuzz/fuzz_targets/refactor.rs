//! Fuzz `yonk refactor` and the primitives of `yonk edit`:
//! `refactor::plan`, the merge replay's `refactor::apply_to_file`, and the
//! splices of `yonk_core::edit`. None may panic, and a refactor of files
//! that parse must never give one that doesn't.
//!
//! Input layout (shorter inputs are ignored):
//! - byte 0 picks a case: the paths of the defining file and of a caller;
//! - byte 1 picks the refactor (`% 3`: rename, add or remove a parameter)
//!   and the edit primitive (`/ 3 % 6`: replace, insert after, insert
//!   before, delete, patch, rename);
//! - byte 2 holds the parameter's index (low 2 bits) and which function or
//!   entity of the first file to work on (the other 6);
//! - the rest is split on the first NUL into the two files, decoded lossily,
//!   as the CLI decodes them. The second is also the edit primitives' text.

#![no_main]

use libfuzzer_sys::fuzz_target;
use std::path::Path;
use yonk_core::edit::{self, EditError, RenameScope, Splice};
use yonk_core::refactor::{self, Op, RefactorError, SigChange, SourceFile};
use yonk_core::{Entity, EntityKind, Language};

/// The defining file, then the caller. Saved seeds pick a case by index:
/// keep the order and the length.
const CASES: [[&str; 2]; 7] = [
    ["src/lib.ts", "src/app.ts"],
    ["src/lib.tsx", "src/app.tsx"],
    ["src/lib.js", "src/app.js"],
    ["pkg/lib.py", "pkg/app.py"],
    // One package, then two (the caller imports `example.com/m/util`).
    ["util/lib.go", "util/app.go"],
    ["util/lib.go", "app/app.go"],
    ["src/m.rs", "src/n.rs"],
];

/// No seed uses this name, so a rename to it rarely collides. Capitalized:
/// Go refuses to unexport a function that another package calls.
const FRESH: &str = "ZqFresh";

/// The operation on `symbol`, defined in `file`.
fn make_op(kind: u8, lang: Language, file: &str, symbol: &str, index: usize) -> Op {
    let (file, symbol) = (file.to_string(), symbol.to_string());
    let change = match kind {
        0 => {
            return Op::Rename {
                file,
                symbol,
                to: FRESH.to_string(),
                via: vec![],
            }
        }
        1 => SigChange::Add {
            index,
            param: match lang.name() {
                "typescript" | "tsx" => "zq: number",
                "go" => "zq int",
                "rust" => "zq: u32",
                _ => "zq",
            }
            .to_string(),
            arg: "0".to_string(),
        },
        _ => SigChange::Remove { index, name: None },
    };
    Op::Signature {
        file,
        symbol,
        changes: vec![change],
        via: vec![],
    }
}

/// Check one rewritten file: it differs from its input and, when both inputs
/// parsed, parses. A parse cut off by its time budget (a loaded machine)
/// proves nothing, so only a syntax error fails.
fn check_output(what: &str, op: &Op, files: &[SourceFile; 2], parsed: bool, path: &str, out: &str) {
    let input = files.iter().find(|f| f.path == path);
    let input = input.unwrap_or_else(|| panic!("{what} rewrote {path}, not an input\n{op:?}"));
    assert!(
        out != input.text,
        "{what} lists {path}, unchanged\n{op:?}\ninputs: {files:#?}"
    );
    if !parsed {
        return;
    }
    let lang = Language::from_path(Path::new(path)).expect("registered language");
    if let Err(EditError::Syntax { line }) = edit::verify(lang, out) {
        panic!("{what}: {path} no longer parses (line {line})\n{op:?}\ninputs: {files:#?}\noutput: {out:?}");
    }
}

/// A refusal is fine, except [`RefactorError::Verify`] on files that parse:
/// the refactor itself broke one. (That error also covers a parse cut off by
/// its time budget: replay such a crash alone before believing it.)
fn check_error(what: &str, op: &Op, files: &[SourceFile; 2], parsed: bool, err: &RefactorError) {
    assert!(
        !(parsed && matches!(err, RefactorError::Verify { .. })),
        "{what}: {err}\n{op:?}\ninputs: {files:#?}"
    );
}

/// Plan `op` over both files, then replay the planned operation on each, as
/// a merge does.
fn run_refactor(op: &Op, files: &[SourceFile; 2], parsed: bool) {
    let plan = match refactor::plan(files, op) {
        Ok(plan) => plan,
        Err(err) => return check_error("plan", op, files, parsed, &err),
    };
    for c in &plan.changes {
        check_output("plan", &plan.op, files, parsed, &c.path, &c.new_text);
    }
    for f in files {
        match refactor::apply_to_file(&plan.op, f.path, f.text) {
            Ok(Some(out)) => check_output("replay", &plan.op, files, parsed, f.path, &out),
            Ok(None) => {}
            Err(err) => check_error("replay", &plan.op, files, parsed, &err),
        }
    }
}

/// Run one edit primitive on `entity` of `src`, with `text` as the new text.
/// The splices must apply. The result need not parse (`text` is arbitrary,
/// and `yonk edit` refuses to write what doesn't), but checking it must not
/// panic.
fn run_edit(kind: u8, lang: Language, src: &str, entity: &Entity, line: usize, text: &str) {
    let span = entity.span.clone();
    let splices: Vec<Splice> = match kind {
        // The CLI refuses blank text for these.
        0..=2 if text.trim().is_empty() => return,
        0 => vec![edit::replace(src, span, text)],
        1 => vec![edit::insert_after(src, span, text)],
        2 => vec![edit::insert_before(src, span, text)],
        3 => vec![edit::delete(src, span)],
        4 => {
            let old = src[span.clone()].lines().nth(line).unwrap_or_default();
            match edit::patch(src, span, old, text) {
                Ok(splice) => vec![splice],
                Err(_) => return,
            }
        }
        _ => match edit::rename(lang, src, span, &entity.name, FRESH, RenameScope::File) {
            Ok(splices) => splices,
            Err(_) => return,
        },
    };
    match edit::apply(src, &splices) {
        Ok(out) => drop(edit::verify(lang, &out)),
        Err(err) => panic!(
            "edit {kind} on {entity:?}: {err}\nsplices: {splices:?}\nsource: {src:?}\ntext: {text:?}"
        ),
    }
}

fuzz_target!(|data: &[u8]| {
    let &[case, ops, pick, ref rest @ ..] = data else {
        return;
    };
    let [def_path, caller_path] = CASES[usize::from(case) % CASES.len()];
    let (index, pick) = (usize::from(pick & 3), usize::from(pick >> 2));
    let mut parts = rest.splitn(2, |&b| b == 0);
    let mut next = || String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
    let (def, caller) = (next(), next());

    let lang = Language::from_path(Path::new(def_path)).expect("registered language");
    let entities = edit::verify(lang, &def);
    // `plan` must refuse a file that doesn't parse, not panic on it.
    let parsed = entities.is_ok() && edit::verify(lang, &caller).is_ok();
    let entities = entities.unwrap_or_default();

    let functions: Vec<&Entity> = entities
        .iter()
        .filter(|e| e.kind == EntityKind::Function)
        .collect();
    let symbol = match functions.len() {
        0 => "foo",
        n => functions[pick % n].name.as_str(),
    };
    let files = [
        SourceFile {
            path: def_path,
            text: &def,
        },
        SourceFile {
            path: caller_path,
            text: &caller,
        },
    ];
    let op = make_op(ops % 3, lang, def_path, symbol, index);
    run_refactor(&op, &files, parsed);

    let named: Vec<&Entity> = entities
        .iter()
        .filter(|e| e.kind != EntityKind::Interstitial)
        .collect();
    if !named.is_empty() {
        let entity = named[pick % named.len()];
        run_edit(ops / 3 % 6, lang, &def, entity, index, &caller);
    }
});
