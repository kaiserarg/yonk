pub struct Id(u32);

impl Id {
    pub fn get(&self) -> u32 {
        self.0
    }
}
