pub fn load(path: &str) -> String {
    path.to_string()
}

pub fn main_entry() {
    let _ = load("a");
}

pub fn reload() {
    let _ = load("b");
}
