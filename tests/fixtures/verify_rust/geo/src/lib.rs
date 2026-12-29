pub mod shapes;
mod util;

pub use shapes::Circle;

pub fn version() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_a_version() {
        assert_eq!(version(), 1);
    }
}
