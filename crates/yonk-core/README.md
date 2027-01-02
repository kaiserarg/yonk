# yonk-core

The library behind [Yonk](https://github.com/kaiserarg/yonk), the
agent-native semantic merge engine. It merges code function by function
(entity by entity) instead of line by line, so two changes that merely sit
near each other no longer conflict, and it flags semantic breaks that a line
merge lets through.

Most people want the `yonk` command (`cargo install yonk`), which registers
this engine as a Git merge driver. Use this crate to embed the merge in your
own tool.

```rust
use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

let base = "def a():\n    return 1\n";
let ours = "def a():\n    return 1\n\ndef b():\n    return 2\n";
let theirs = "def z():\n    return 0\n\ndef a():\n    return 1\n";
match merge_files(Path::new("app.py"), base, ours, theirs, &MergeOptions::default()) {
    Ok(MergeOutcome::Clean(merged)) => print!("{merged}"),
    Ok(MergeOutcome::Conflict { merged, conflicts }) => {
        eprintln!("{conflicts} conflict(s)");
        print!("{merged}");
    }
    Err(e) => eprintln!("merge failed: {e}"),
}
```

Entity-level merging covers TypeScript, TSX, JavaScript, Python, Go, Java and
Rust (tree-sitter). Every other file, and any file the entity merge cannot handle,
falls back to a normal three-way line merge.

Licensed under Apache-2.0.
