use crate::util::square;

pub struct Circle {
    pub r: f64,
}

impl Circle {
    pub fn area(&self) -> f64 {
        3.0 * square(self.r)
    }
}

pub fn perimeter(r: f64) -> f64 {
    6.0 * r
}
