//! Fuzz `yonk_core::merge_files`: it must never panic, whatever the input.
//!
//! Input layout: the low 4 bits of the first byte pick the path. The
//! rest is split on NUL bytes into base, ours and theirs (missing parts are
//! empty). Bytes are decoded lossily, since git hands the driver files that
//! need not be UTF-8 and the CLI decodes them the same way.

#![no_main]

use libfuzzer_sys::fuzz_target;
use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

// Keep 16 entries so sel % len uses only the low 4 bits. Preserve indices for saved seeds.
const PATHS: [&str; 16] = [
    "f.ts", "f.tsx", "f.js", "f.jsx", "f.py", "f.go", "f.txt", "f.mjs", "f.rs", "f.java", "f.mts",
    "f.cts", "f.pyi", "f.cjs", "f.rs", "f.java",
];

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let path = Path::new(PATHS[usize::from(sel) % PATHS.len()]);
    let mut parts = rest.splitn(3, |&b| b == 0);
    let mut next = || String::from_utf8_lossy(parts.next().unwrap_or_default()).into_owned();
    let (base, ours, theirs) = (next(), next(), next());
    // Small limit too, so the too-large fallback is fuzzed as well.
    let limit = if sel & 0x80 != 0 { 64 } else { 1024 * 1024 };
    let opts = MergeOptions {
        max_file_bytes: limit,
        ..MergeOptions::default()
    };
    let outcome = merge_files(path, &base, &ours, &theirs, &opts)
        .expect("merge_files returns Ok for every input");
    // Cheap sanity checks that hold for any input.
    if ours == theirs || theirs == base {
        assert_eq!(outcome, MergeOutcome::Clean(ours.clone()));
    } else if ours == base {
        assert_eq!(outcome, MergeOutcome::Clean(theirs.clone()));
    }
    if let MergeOutcome::Conflict { conflicts, .. } = outcome {
        assert!(conflicts > 0, "a conflict outcome has at least one block");
    }
});
