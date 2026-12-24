//! This crate's integration tests as one program: `build.rs` lists the files
//! (see `suite_gen.rs`). Run one file's tests with
//! `cargo test -p yonk-core --test suite <file>::`.

// Every file has its own copy of the shared helpers it includes.
#![allow(clippy::duplicate_mod)]

include!(concat!(env!("OUT_DIR"), "/suite.rs"));

/// The build script watches this file, not the whole directory: watching that
/// would rebuild the crate after every edit to a test.
#[test]
fn every_test_file_is_in_the_suite() {
    let root = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo test sets it");
    let root = std::path::Path::new(&root);
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(root.join("tests")).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let Some(stem) = name.strip_suffix(".rs") else {
            continue;
        };
        let own_target = manifest.contains(&format!("path = \"tests/{name}\""));
        if !own_target && !FILES.contains(&stem) {
            missing.push(name);
        }
    }
    assert!(
        missing.is_empty(),
        "not built into the suite yet: {missing:?}; run `touch crates/yonk-core/tests/suite.rs` and test again"
    );
}
