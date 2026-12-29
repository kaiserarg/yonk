//! Computes `YONK_SCAN_FINGERPRINT`, the scan cache's version: a hash of the
//! scanner, parser and manifest sources (see `src/verify/fingerprint.rs`),
//! and lists the integration tests for `tests/suite.rs` (see `suite_gen.rs`).

#[path = "src/verify/fingerprint.rs"]
mod fingerprint;
mod suite_gen;

fn main() {
    let root = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let pkg = std::env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    let value = fingerprint::fingerprint(std::path::Path::new(&root), &pkg)
        .unwrap_or_else(|e| panic!("cannot fingerprint scanner sources under {root}: {e}"));
    println!("cargo:rustc-env=YONK_SCAN_FINGERPRINT={value}");
    let out = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    suite_gen::write(std::path::Path::new(&root), std::path::Path::new(&out))
        .unwrap_or_else(|e| panic!("cannot list the integration tests: {e}"));
    for path in [
        "src/verify",
        "src/parse",
        "Cargo.toml",
        "suite_gen.rs",
        "tests/suite.rs",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
}
