use std::path::Path;

fn helper_b() -> u32 {
    2
}

// ---- fixtures

fn load(p: &Path) -> bool {
    p.exists()
}
