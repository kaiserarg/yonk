use geo_core::Circle;

#[test]
fn circle_area() {
    assert!(Circle { r: 1.0 }.area() > 0.0);
}
