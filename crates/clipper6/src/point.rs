// SPDX-License-Identifier: AGPL-3.0-only
//! Integer points in Studio's scaled units, one unit being 1e-5 mm. `coord_t` is a
//! 32-bit integer (libslic3r.h of Bambu Studio v02.09.02.62) and so is Clipper's `cInt`
//! (`CLIPPERLIB_INT32`). Coordinate arithmetic wraps like the release build does.
use std::fmt::Debug;

/// Coordinate type of both Clipper and libslic3r.
#[allow(non_camel_case_types)]
pub type coord_t = i32;

pub const SCALING_FACTOR: f64 = 0.00001;
/// `EPSILON`, in millimetres.
pub const EPSILON: f64 = 1e-4;
/// `scale_(EPSILON)`, kept as the quotient that the macro evaluates.
pub const SCALED_EPSILON: f64 = EPSILON / SCALING_FACTOR;

/// Clipper's `IntPoint`, with or without the Z of `CLIPPERLIB_USE_XYZ`.
pub trait IntPoint: Copy + Default + PartialEq + Debug {
    const HAS_Z: bool;
    /// `IntPoint2d`: Z is zero.
    fn new(x: i32, y: i32) -> Self;
    fn x(&self) -> i32;
    fn y(&self) -> i32;
    fn z(&self) -> i32;
    fn set_x(&mut self, x: i32);
    fn set_y(&mut self, y: i32);
    fn set_z(&mut self, z: i32);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// Point of `ClipperLib_Z`. Equality includes Z, exactly as in Clipper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ZPoint {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl IntPoint for Point {
    const HAS_Z: bool = false;
    #[inline]
    fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
    #[inline]
    fn x(&self) -> i32 {
        self.x
    }
    #[inline]
    fn y(&self) -> i32 {
        self.y
    }
    #[inline]
    fn z(&self) -> i32 {
        0
    }
    #[inline]
    fn set_x(&mut self, x: i32) {
        self.x = x;
    }
    #[inline]
    fn set_y(&mut self, y: i32) {
        self.y = y;
    }
    #[inline]
    fn set_z(&mut self, _: i32) {}
}

impl IntPoint for ZPoint {
    const HAS_Z: bool = true;
    #[inline]
    fn new(x: i32, y: i32) -> Self {
        Self { x, y, z: 0 }
    }
    #[inline]
    fn x(&self) -> i32 {
        self.x
    }
    #[inline]
    fn y(&self) -> i32 {
        self.y
    }
    #[inline]
    fn z(&self) -> i32 {
        self.z
    }
    #[inline]
    fn set_x(&mut self, x: i32) {
        self.x = x;
    }
    #[inline]
    fn set_y(&mut self, y: i32) {
        self.y = y;
    }
    #[inline]
    fn set_z(&mut self, z: i32) {
        self.z = z;
    }
}

impl Point {
    /// `Point(double, double)`: rounds with `lrint`, ties to even.
    pub fn lrint(x: f64, y: f64) -> Self {
        let lrint = |v: f64| v.round_ties_even() as i64 as i32;
        Self {
            x: lrint(x),
            y: lrint(y),
        }
    }

    pub fn cast(self) -> Vec2d {
        Vec2d {
            x: f64::from(self.x),
            y: f64::from(self.y),
        }
    }

    /// `Point::rotate(cos_a, sin_a)`.
    pub fn rotated(self, cos_a: f64, sin_a: f64) -> Self {
        let Vec2d { x, y } = self.cast();
        Self {
            x: cos_a.mul_add(x, -(sin_a * y)).round() as i32,
            y: cos_a.mul_add(y, sin_a * x).round() as i32,
        }
    }

    /// Twice the signed area of the triangle `p1`, `p2`, `self`; exact before the cast.
    pub fn ccw(self, p1: Point, p2: Point) -> f64 {
        let (u, v) = (p2 - p1, self - p1);
        (i64::from(u.x) * i64::from(v.y) - i64::from(u.y) * i64::from(v.x)) as f64
    }

    /// Index of the closest point, the first one of equally close points.
    pub fn nearest_point_index(self, points: &[Point]) -> Option<usize> {
        let sqr = |v: i32| f64::from(v) * f64::from(v);
        let (mut idx, mut distance) = (None, -1.0);
        for (i, p) in points.iter().enumerate() {
            let mut d = sqr(self.x.wrapping_sub(p.x));
            if distance != -1.0 && d > distance {
                continue;
            }
            d += sqr(self.y.wrapping_sub(p.y));
            if distance != -1.0 && d > distance {
                continue;
            }
            idx = Some(i);
            distance = d;
            if distance < EPSILON {
                break;
            }
        }
        idx
    }
}

impl std::ops::Add for Point {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self {
            x: self.x.wrapping_add(rhs.x),
            y: self.y.wrapping_add(rhs.y),
        }
    }
}

impl std::ops::Sub for Point {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self {
            x: self.x.wrapping_sub(rhs.x),
            y: self.y.wrapping_sub(rhs.y),
        }
    }
}

/// Eigen's `Vec2d`. Its operators are separate functions in C++, so clang never contracts
/// across them; only the body of `cross2` is fused.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2d {
    pub x: f64,
    pub y: f64,
}

impl Vec2d {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn dot(self, rhs: Self) -> f64 {
        self.x * rhs.x + self.y * rhs.y
    }

    pub fn squared_norm(self) -> f64 {
        self.dot(self)
    }

    pub fn norm(self) -> f64 {
        self.squared_norm().sqrt()
    }

    pub fn normalized(self) -> Self {
        let z = self.squared_norm();
        if z > 0.0 {
            Self::new(self.x / z.sqrt(), self.y / z.sqrt())
        } else {
            self
        }
    }

    /// `cast<coord_t>()`: truncates, saturating like `fcvtzs`.
    pub fn trunc(self) -> Point {
        Point {
            x: self.x as i32,
            y: self.y as i32,
        }
    }
}

impl std::ops::Add for Vec2d {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl std::ops::Sub for Vec2d {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl std::ops::Mul<f64> for Vec2d {
    type Output = Self;
    fn mul(self, rhs: f64) -> Self {
        Self::new(self.x * rhs, self.y * rhs)
    }
}

pub fn cross2(a: Vec2d, b: Vec2d) -> f64 {
    a.x.mul_add(b.y, -(a.y * b.x))
}
