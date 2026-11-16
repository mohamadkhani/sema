use std::fmt;

pub const LIMIT: usize = 4;

pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn origin() -> Self {
        Self { x: 0.0, y: 0.0 }
    }

    pub fn total(xs: &[i32]) -> i32 {
        let mut sum = 0;
        for x in xs {
            sum += x;
        }
        sum
    }
}

impl fmt::Display for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

pub trait Shape {
    fn area(&self) -> f64;
    fn name(&self) -> &str {
        "shape"
    }
}

pub fn parse(input: &str) -> Option<u32> {
    input.trim().parse().ok()
}
