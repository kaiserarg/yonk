mod common;

use geo_core::shapes::perimeter;

#[test]
fn perimeter_is_positive() {
    common::check(perimeter(1.0));
}
