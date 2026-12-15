use std::path::Path;

fn helper_a() -> u32 {
    1
}

fn helper_b() -> u32 {
    2
}

// ---- fixtures

fn load(p: &Path) -> bool {
    p.exists()
}
