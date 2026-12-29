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

    /// Adds one.
    pub fn incr(&mut self) {
        self.n += 1;
    }

    #[inline]
    pub fn reset(&mut self) {
        self.n = 0;
    }
}

impl Default for Counter {
    fn default() -> Self {
        Self::new()
    }
}
