pub struct Id(u32);

impl Id {
    pub fn get(&self) -> u32 {
        self.0
    }
}

impl From<u32> for Id {
    fn from(v: u32) -> Self {
        Id(v)
    }
}
