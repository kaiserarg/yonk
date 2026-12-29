//! A sample with one of every entity kind the Rust pack knows.
#![allow(dead_code)]

use std::collections::HashMap;
use std::fmt;
extern crate core;

mod parse;
#[cfg(test)]
mod helpers;

/// Largest size.
pub const MAX: usize = 1024;
static GREETING: &str = "hi";
const _: () = assert!(MAX > 0);

/// A point.
#[derive(Debug, Clone)]
pub struct Point<T> {
    pub x: T,
    pub y: T,
}

pub enum Shape {
    Circle(f64),
    Square(f64),
}

union Bits {
    i: u32,
    f: f32,
}

pub type Map = HashMap<String, usize>;

// Loose comment, separated by a blank line: annotates nothing.

/// Builds things.
pub fn build(n: usize) -> Vec<usize> {
    (0..n).collect()
}

macro_rules! square {
    ($x:expr) => {
        $x * $x
    };
}

impl<T: Copy> Point<T> {
    /// Makes a point.
    #[must_use]
    pub fn new(x: T, y: T) -> Self {
        Self { x, y }
    }

    pub const ORIGIN_NAME: &'static str = "origin";

    fn swap(self) -> Self {
        Self { x: self.y, y: self.x }
    }
}

impl<T: fmt::Display> fmt::Display for Point<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

unsafe impl Send for Bits {}

pub trait Area {
    type Unit;
    const SIDES: u8;
    fn area(&self) -> f64;
    fn double(&self) -> f64 {
        self.area() * 2.0
    }
}

thread_local! {
    static COUNTER: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds() {
        assert_eq!(build(2), vec![0, 1]);
    }

    struct Fixture;

    impl Fixture {
        fn go(&self) {}
    }
}
