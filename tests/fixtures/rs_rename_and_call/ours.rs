pub fn read_config(path: &str) -> String {
    path.to_string()
}

pub fn main_entry() {
    let _ = read_config("a");
}
