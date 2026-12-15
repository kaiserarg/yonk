//! Linker setup for the Node addon; a no-op without the `napi` feature.

fn main() {
    #[cfg(feature = "napi")]
    napi_build::setup();
}
