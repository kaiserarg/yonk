use geo_core::shapes::perimeter;

fn main() {
    println!("{}", perimeter(2.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs() {
        main();
    }
}
