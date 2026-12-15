use crate::shape::Shape;

/// The area of a shape.
pub fn area(shape: &Shape) -> f64 {
    let pi = std::f64::consts::PI;
    match shape {
        Shape::Circle(r) => pi * r * r,
        Shape::Square(s) => s * s,
        Shape::Rect { w, h } => w * h,
        // Heron's formula.
        Shape::Triangle(a, b, c) => {
            let s = (a + b + c) / 2.0;
            (s * (s - a) * (s - b) * (s - c)).sqrt()
        }
    }
}
