pub struct Counter {
    n: u64,
}

impl Counter {
    pub fn new() -> Self {
        Self { n: 0 }
    }

    pub fn get(&self) -> u64 {
        self.n
    }
}

impl Default for Counter {
    fn default() -> Self {
        Self::new()
    }
}
