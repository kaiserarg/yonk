//! Computes `YONK_SCAN_FINGERPRINT`, the scan cache's version: a hash of the
//! scanner, parser and manifest sources (see `src/verify/fingerprint.rs`).

#[path = "src/verify/fingerprint.rs"]
mod fingerprint;

fn main() {
    let root = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let pkg = std::env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    let value = fingerprint::fingerprint(std::path::Path::new(&root), &pkg)
        .unwrap_or_else(|e| panic!("cannot fingerprint scanner sources under {root}: {e}"));
    println!("cargo:rustc-env=YONK_SCAN_FINGERPRINT={value}");
    for path in ["src/verify", "src/parse", "Cargo.toml"] {
        println!("cargo:rerun-if-changed={path}");
    }
}
