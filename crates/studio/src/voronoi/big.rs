// SPDX-License-Identifier: AGPL-3.0-only
//! Numbers of the exact predicates: Boost.Polygon 1.84, detail/voronoi_ctypes.hpp (Andrii
//! Sydorchuk, Boost Software License 1.0).
use std::ops::{Add, Div, Mul, Neg, Sub};

const CHUNKS: usize = 64;
const TWO_32: f64 = 4_294_967_296.;

/// `extended_int<64>`: the sign of `count` is that of the number. A difference can keep one
/// leading zero, which `scaled()` then counts among the leading three.
#[derive(Clone, Copy)]
pub struct Big {
    count: i32,
    chunks: [u32; CHUNKS],
}

impl From<i64> for Big {
    fn from(value: i64) -> Self {
        let magnitude = value.unsigned_abs();
        let mut chunks = [0; CHUNKS];
        chunks[0] = magnitude as u32;
        chunks[1] = (magnitude >> 32) as u32;
        let count = if magnitude == 0 { 0 } else { 1 + i32::from(chunks[1] != 0) };
        Self { count: count * value.signum() as i32, chunks }
    }
}

impl Big {
    pub fn is_zero(&self) -> bool {
        self.count == 0
    }

    pub fn is_negative(&self) -> bool {
        self.count < 0
    }

    fn magnitude(&self) -> &[u32] {
        &self.chunks[..self.count.unsigned_abs() as usize]
    }

    fn added(a: &[u32], b: &[u32]) -> Self {
        let (a, b) = if a.len() < b.len() { (b, a) } else { (a, b) };
        let mut chunks = [0; CHUNKS];
        let mut carry = 0_u64;
        for (i, chunk) in chunks[..a.len()].iter_mut().enumerate() {
            carry += u64::from(a[i]) + b.get(i).map_or(0, |&b| u64::from(b));
            *chunk = carry as u32;
            carry >>= 32;
        }
        let mut count = a.len();
        if carry != 0 && count != CHUNKS {
            chunks[count] = carry as u32;
            count += 1;
        }
        Self { count: count as i32, chunks }
    }

    fn difference(a: &[u32], b: &[u32]) -> Self {
        if a.len() < b.len() {
            return -Self::larger_minus(b, a);
        }
        if a.len() == b.len() {
            let Some(top) = (0..a.len()).rev().find(|&i| a[i] != b[i]) else {
                return Self::from(0);
            };
            let (a, b) = (&a[..=top], &b[..=top]);
            return if a[top] < b[top] {
                -Self::larger_minus(b, a)
            } else {
                Self::larger_minus(a, b)
            };
        }
        Self::larger_minus(a, b)
    }

    fn larger_minus(a: &[u32], b: &[u32]) -> Self {
        let mut chunks = [0; CHUNKS];
        let mut borrow = false;
        for i in 0..a.len() {
            let b = b.get(i).copied().unwrap_or(0);
            chunks[i] = a[i].wrapping_sub(b).wrapping_sub(borrow.into());
            borrow = a[i] < b || a[i] == b && borrow;
        }
        let count = a.len() - usize::from(chunks[a.len() - 1] == 0);
        Self { count: count as i32, chunks }
    }

    fn multiplied(a: &[u32], b: &[u32]) -> Self {
        let mut chunks = [0; CHUNKS];
        let mut count = CHUNKS.min(a.len() + b.len() - 1);
        let mut current = 0_u64;
        for (shift, chunk) in chunks[..count].iter_mut().enumerate() {
            let mut next = 0;
            for (first, &a) in a.iter().enumerate().take(shift + 1) {
                if let Some(&b) = b.get(shift - first) {
                    let product = u64::from(a) * u64::from(b);
                    current += product & 0xffff_ffff;
                    next += product >> 32;
                }
            }
            *chunk = current as u32;
            current = next + (current >> 32);
        }
        if current != 0 && count != CHUNKS {
            chunks[count] = current as u32;
            count += 1;
        }
        Self { count: count as i32, chunks }
    }

    /// `p()`: a double and a power of two.
    fn scaled(&self) -> (f64, i32) {
        let chunks = self.magnitude();
        let top = &chunks[chunks.len().saturating_sub(3)..];
        let value = top.iter().rev().fold(0., |v, &chunk| v * TWO_32 + f64::from(chunk));
        let exponent = 32 * (chunks.len() - top.len()) as i32;
        (if self.is_negative() { -value } else { value }, exponent)
    }

    /// `d()`.
    pub fn to_f64(self) -> f64 {
        let (value, exponent) = self.scaled();
        ldexp(value, exponent)
    }
}

impl Neg for Big {
    type Output = Self;

    fn neg(self) -> Self {
        Self { count: -self.count, ..self }
    }
}

impl Add for Big {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        if self.is_zero() {
            return other;
        }
        if other.is_zero() {
            return self;
        }
        let (a, b) = (self.magnitude(), other.magnitude());
        let sum = if self.is_negative() == other.is_negative() {
            Self::added(a, b)
        } else {
            Self::difference(a, b)
        };
        if self.is_negative() { -sum } else { sum }
    }
}

impl Sub for Big {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        self + -other
    }
}

impl Mul for Big {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::from(0);
        }
        let product = Self::multiplied(self.magnitude(), other.magnitude());
        if self.is_negative() == other.is_negative() { product } else { -product }
    }
}

impl Mul<i64> for Big {
    type Output = Self;

    fn mul(self, other: i64) -> Self {
        self * Self::from(other)
    }
}

/// `value * 2^exponent`.
fn ldexp(mut value: f64, mut exponent: i32) -> f64 {
    let power = |e: i32| f64::from_bits(((1023 + e) as u64) << 52);
    while exponent > 1023 {
        value *= power(1023);
        exponent -= 1023;
    }
    // Stays above the denormals until the last step.
    while exponent < -1022 {
        value *= power(-969);
        exponent += 969;
    }
    value * power(exponent)
}

/// A mantissa from 0.5 to 1 and its exponent.
fn frexp(value: f64) -> (f64, i32) {
    const EXPONENT: u64 = 0x7ff << 52;
    if value == 0. || !value.is_finite() {
        return (value, 0);
    }
    if value.is_subnormal() {
        let (mantissa, exponent) = frexp(value * TWO_32 * TWO_32);
        return (mantissa, exponent - 64);
    }
    let bits = value.to_bits();
    let exponent = (bits & EXPONENT) >> 52;
    (f64::from_bits(bits & !EXPONENT | 1022 << 52), exponent as i32 - 1022)
}

/// `extended_exponent_fpt<double>`.
#[derive(Clone, Copy)]
pub struct Wide {
    pub mantissa: f64,
    exponent: i32,
}

/// `MAX_SIGNIFICANT_EXP_DIF`.
const SIGNIFICANT: i32 = 54;

impl Wide {
    fn new(value: f64, exponent: i32) -> Self {
        let (mantissa, own) = frexp(value);
        Self { mantissa, exponent: own + exponent }
    }

    pub fn sqrt(self) -> Self {
        let odd = self.exponent & 1;
        let mantissa = if odd != 0 { self.mantissa * 2. } else { self.mantissa };
        Self::new(mantissa.sqrt(), (self.exponent - odd) >> 1)
    }

    pub fn to_f64(self) -> f64 {
        ldexp(self.mantissa, self.exponent)
    }
}

impl From<Big> for Wide {
    fn from(value: Big) -> Self {
        let (value, exponent) = value.scaled();
        Self::new(value, exponent)
    }
}

impl Neg for Wide {
    type Output = Self;

    fn neg(self) -> Self {
        Self::new(-self.mantissa, self.exponent)
    }
}

impl Add for Wide {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        if self.mantissa == 0. || other.exponent > self.exponent + SIGNIFICANT {
            return other;
        }
        if other.mantissa == 0. || self.exponent > other.exponent + SIGNIFICANT {
            return self;
        }
        let (high, low) = if self.exponent >= other.exponent { (self, other) } else { (other, self) };
        let sum = ldexp(high.mantissa, high.exponent - low.exponent) + low.mantissa;
        Self::new(sum, low.exponent)
    }
}

impl Sub for Wide {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        self + -other
    }
}

impl Mul for Wide {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        Self::new(self.mantissa * other.mantissa, self.exponent + other.exponent)
    }
}

impl Div for Wide {
    type Output = Self;

    fn div(self, other: Self) -> Self {
        Self::new(self.mantissa / other.mantissa, self.exponent - other.exponent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_numbers_keep_their_sign_through_carries() {
        let big = |v: i64| Big::from(v);
        let square = big(-(1 << 40)) * big(1 << 40);
        assert_eq!(square.to_f64(), -(2_f64.powi(80)));
        assert_eq!((square + big(1 << 40) * (1 << 40)).to_f64(), 0.);
        assert_eq!((big(1 << 32) - big(1)).to_f64(), 4_294_967_295.);
        assert_eq!((big(3) - big(1 << 33)).to_f64(), 3. - 2_f64.powi(33));
    }

    #[test]
    fn wide_numbers_outlive_the_range_of_doubles() {
        let tiny = Wide::from(Big::from(3)) / Wide::from(Big::from(1 << 40));
        let small = (0..5).fold(tiny, |t, _| t * t * t);
        assert_eq!(small.to_f64(), 0.);
        assert_eq!((small / small).to_f64(), 1.);
        assert_eq!(Wide::from(Big::from(2)).sqrt().to_f64(), 2_f64.sqrt());
    }
}
