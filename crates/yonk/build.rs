//! Lists the integration tests for `tests/suite.rs` (see `suite_gen.rs`).

mod suite_gen;

use std::path::PathBuf;

fn main() {
    let dir = |var: &str| PathBuf::from(std::env::var_os(var).expect("cargo sets it"));
    suite_gen::write(&dir("CARGO_MANIFEST_DIR"), &dir("OUT_DIR"))
        .unwrap_or_else(|e| panic!("cannot list the integration tests: {e}"));
    for path in ["build.rs", "suite_gen.rs", "Cargo.toml", "tests/suite.rs"] {
        println!("cargo:rerun-if-changed={path}");
    }
}
