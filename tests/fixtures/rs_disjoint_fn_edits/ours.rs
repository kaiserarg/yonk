pub struct Config {
    pub verbose: bool,
}

pub fn parse(s: &str) -> usize {
    s.trim().len()
}

pub fn render(n: usize) -> String {
    n.to_string()
}
