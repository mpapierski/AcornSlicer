// SPDX-License-Identifier: AGPL-3.0-only
//! Doubles that carry a bound of their error: Boost.Polygon 1.84, detail/voronoi_robust_fpt.hpp
//! (Andrii Sydorchuk, Boost Software License 1.0).
use super::big::{Big, Wide};
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, Neg, Sub, SubAssign};

/// `robust_fpt<double>`; the error is relative, in units of the last place.
#[derive(Clone, Copy, Debug, Default)]
pub struct Robust {
    pub value: f64,
    pub error: f64,
}

const ROUNDING: f64 = 1.;

/// Neither below nor neither above zero: a sum of the two loses nothing. True for NaN.
fn agree(a: f64, b: f64) -> bool {
    let negative = |v: f64| v < 0.;
    let positive = |v: f64| v > 0.;
    !negative(a) && !negative(b) || !positive(a) && !positive(b)
}

impl Robust {
    pub fn new(value: f64, error: f64) -> Self {
        Self { value, error }
    }

    pub fn exact(value: f64) -> Self {
        Self { value, error: 0. }
    }

    pub fn is_negative(self) -> bool {
        self.value < 0.
    }

    pub fn sqrt(self) -> Self {
        Self { value: self.value.sqrt(), error: self.error.mul_add(0.5, ROUNDING) }
    }
}

impl Neg for Robust {
    type Output = Self;

    fn neg(self) -> Self {
        Self { value: -self.value, ..self }
    }
}

impl Add for Robust {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        let value = self.value + other.value;
        let error = if agree(self.value, other.value) {
            if self.error < other.error { other.error } else { self.error }
        } else {
            let lost = self.value.mul_add(self.error, -(other.value * other.error)) / value;
            if lost < 0. { -lost } else { lost }
        };
        Self { value, error: error + ROUNDING }
    }
}

impl Sub for Robust {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        self + -other
    }
}

impl Mul for Robust {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        Self { value: self.value * other.value, error: self.error + other.error + ROUNDING }
    }
}

impl Div for Robust {
    type Output = Self;

    fn div(self, other: Self) -> Self {
        Self { value: self.value / other.value, error: self.error + other.error + ROUNDING }
    }
}

impl DivAssign for Robust {
    fn div_assign(&mut self, other: Self) {
        self.error += other.error + ROUNDING;
        self.value /= other.value;
    }
}

/// `robust_dif`: a sum whose positive and negative terms meet only at the end.
#[derive(Clone, Copy, Debug, Default)]
pub struct Balance {
    pub positive: Robust,
    pub negative: Robust,
}

impl Balance {
    /// `dif()`.
    pub fn total(self) -> Robust {
        self.positive - self.negative
    }
}

impl Neg for Balance {
    type Output = Self;

    fn neg(self) -> Self {
        Self { positive: self.negative, negative: self.positive }
    }
}

impl AddAssign<Robust> for Balance {
    fn add_assign(&mut self, term: Robust) {
        if term.is_negative() {
            self.negative = self.negative - term;
        } else {
            self.positive = self.positive + term;
        }
    }
}

impl SubAssign<Robust> for Balance {
    fn sub_assign(&mut self, term: Robust) {
        if term.is_negative() {
            self.positive = self.positive - term;
        } else {
            self.negative = self.negative + term;
        }
    }
}

impl AddAssign for Balance {
    fn add_assign(&mut self, other: Self) {
        self.positive = self.positive + other.positive;
        self.negative = self.negative + other.negative;
    }
}

impl SubAssign for Balance {
    fn sub_assign(&mut self, other: Self) {
        *self += -other;
    }
}

impl Mul<Robust> for Balance {
    type Output = Self;

    fn mul(self, factor: Robust) -> Self {
        if factor.is_negative() {
            Self { positive: -self.negative * factor, negative: -self.positive * factor }
        } else {
            Self { positive: self.positive * factor, negative: self.negative * factor }
        }
    }
}

impl DivAssign<Robust> for Balance {
    fn div_assign(&mut self, mut divisor: Robust) {
        if divisor.is_negative() {
            divisor = -divisor;
            *self = -*self;
        }
        self.positive /= divisor;
        self.negative /= divisor;
    }
}

/// `robust_sqrt_expr`: the sum of `a[i] * sqrt(b[i])` without cancellation.
pub fn sqrt1(a: Big, b: Big) -> Wide {
    Wide::from(a) * Wide::from(b).sqrt()
}

/// `a + b`, or their product with the conjugate, `squares`, over `a - b`.
pub fn sum(a: Wide, b: Wide, squares: impl FnOnce() -> Wide) -> Wide {
    if agree(a.mantissa, b.mantissa) { a + b } else { squares() / (a - b) }
}

pub fn sqrt2(a: [Big; 2], b: [Big; 2]) -> Wide {
    sum(sqrt1(a[0], b[0]), sqrt1(a[1], b[1]), || {
        (a[0] * a[0] * b[0] - a[1] * a[1] * b[1]).into()
    })
}

pub fn sqrt3(a: [Big; 3], b: [Big; 3]) -> Wide {
    sum(sqrt2([a[0], a[1]], [b[0], b[1]]), sqrt1(a[2], b[2]), || {
        let square = a[0] * a[0] * b[0] + a[1] * a[1] * b[1] - a[2] * a[2] * b[2];
        sqrt2([square, a[0] * a[1] * 2], [1.into(), b[0] * b[1]])
    })
}

pub fn sqrt4(a: [Big; 4], b: [Big; 4]) -> Wide {
    let halves = [sqrt2([a[0], a[1]], [b[0], b[1]]), sqrt2([a[2], a[3]], [b[2], b[3]])];
    sum(halves[0], halves[1], || {
        let square = a[0] * a[0] * b[0] + a[1] * a[1] * b[1]
            - a[2] * a[2] * b[2]
            - a[3] * a[3] * b[3];
        sqrt3([square, a[0] * a[1] * 2, a[2] * a[3] * -2], [1.into(), b[0] * b[1], b[2] * b[3]])
    })
}
