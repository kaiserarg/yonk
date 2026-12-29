/// A shape.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A circle, by radius.
    Circle(f64),
    /// A square, by side.
    Square(f64),
    /// A rectangle, by width and height.
    Rect { w: f64, h: f64 },
    /// A triangle, by its sides.
    #[allow(dead_code)]
    Triangle(f64, f64, f64),
}

pub fn unit() -> Shape {
    Shape::Square(1.0)
}
