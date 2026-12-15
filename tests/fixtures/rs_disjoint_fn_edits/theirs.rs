pub struct Config {
    pub verbose: bool,
    pub quiet: bool,
}

pub fn parse(s: &str) -> usize {
    s.len()
}

pub fn render(n: usize) -> String {
    format!("{n}")
}
