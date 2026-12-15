pub fn square(x: f64) -> f64 {
    x * x
}

pub fn cube(x: f64) -> f64 {
    x * x * x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squares() {
        assert_eq!(square(2.0), 4.0);
    }
}
