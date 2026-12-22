// SPDX-License-Identifier: AGPL-3.0-only
//! `std::mt19937_64` (Matsumoto and Nishimura) with the distributions of libc++.

const N: usize = 312;

pub struct Mt19937 {
    state: [u64; N],
    next: usize,
}

impl Default for Mt19937 {
    /// The seed of a default-constructed generator.
    fn default() -> Self {
        Self::new(5489)
    }
}

impl Mt19937 {
    pub fn new(seed: u64) -> Self {
        let mut state = [seed; N];
        for i in 1..N {
            let last: u64 = state[i - 1];
            let mixed = (last ^ last >> 62).wrapping_mul(6_364_136_223_846_793_005);
            state[i] = mixed.wrapping_add(i as u64);
        }
        Self { state, next: N }
    }

    pub fn next(&mut self) -> u64 {
        if self.next == N {
            for i in 0..N {
                let high = self.state[i] & 0xffff_ffff_8000_0000;
                let x = high | self.state[(i + 1) % N] & 0x7fff_ffff;
                let twist = if x & 1 == 1 { 0xb502_6f5a_a966_19e9 } else { 0 };
                self.state[i] = self.state[(i + N / 2) % N] ^ x >> 1 ^ twist;
            }
            self.next = 0;
        }
        let mut x = self.state[self.next];
        self.next += 1;
        x ^= x >> 29 & 0x5555_5555_5555_5555;
        x ^= x << 17 & 0x71d6_7fff_eda6_0000;
        x ^= x << 37 & 0xfff7_eee0_0000_0000;
        x ^ x >> 43
    }

    /// `uniform_real_distribution<double>`: from 0 to 1.
    pub fn canonical(&mut self) -> f64 {
        self.next() as f64 / 2_f64.powi(64)
    }

    /// `std::shuffle()`
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in 0..items.len().saturating_sub(1) {
            let other = i + self.below((items.len() - i) as u32) as usize;
            items.swap(i, other);
        }
    }

    /// `uniform_int_distribution<>(0, count - 1)`: draws the needed bits until they fit.
    pub fn below(&mut self, count: u32) -> u32 {
        if count == 1 {
            return 0;
        }
        let mask = count.next_power_of_two() - 1;
        loop {
            let bits = self.next() as u32 & mask;
            if bits < count {
                return bits;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ten_thousandth_number_is_that_of_the_standard() {
        let mut random = Mt19937::default();
        let last = (0..10_000).map(|_| random.next()).last();
        assert_eq!(last, Some(9_981_545_732_273_789_042));
    }
}
