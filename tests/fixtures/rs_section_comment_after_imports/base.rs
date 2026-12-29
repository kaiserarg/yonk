use std::path::Path;

// ---- fixtures

fn load(p: &Path) -> bool {
    p.exists()
}
