/// A shape.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A circle, by radius.
    Circle(f64),
    /// A square, by side.
    Square(f64),
    Rect(f64, f64),
}

pub fn unit() -> Shape {
    Shape::Square(1.0)
}
