// SPDX-License-Identifier: AGPL-3.0-only
//! Independent std::mt19937_64 streams for reproducing Studio's geometry and routing choices.
pub(crate) fn words(seed: u64) -> impl FnMut() -> u64 {
    const N: usize = 312;
    let mut state = [0_u64; N];
    state[0] = seed;
    for i in 1..N {
        let p = state[i - 1];
        state[i] = (p ^ (p >> 62))
            .wrapping_mul(6364136223846793005)
            .wrapping_add(i as u64);
    }
    let mut i = 0;
    move || {
        const LOW: u64 = (1 << 31) - 1;
        let x = (state[i] & !LOW) | (state[(i + 1) % N] & LOW);
        let mut y = state[(i + N / 2) % N] ^ (x >> 1);
        if x & 1 != 0 {
            y ^= 0xb5026f5aa96619e9;
        }
        state[i] = y;
        i = (i + 1) % N;
        y ^= (y >> 29) & 0x5555555555555555;
        y ^= (y << 17) & 0x71d67fffeda60000;
        y ^= (y << 37) & 0xfff7eee000000000;
        y ^= y >> 43;
        y
    }
}

#[test]
fn default_cpp_seed_matches_visits_across_a_twist() {
    // std::mt19937_64{} from libc++ with its default seed.
    let mut stream = std::iter::repeat_with(words(5489));
    assert_eq!(stream.next(), Some(14_514_284_786_278_117_030));
    assert_eq!(stream.nth(310), Some(1_370_093_900_783_164_344));
    assert_eq!(stream.next(), Some(6_776_537_281_339_823_025));
}
