// SPDX-License-Identifier: AGPL-3.0-only
//! Adapted from Bambu Studio v02.09.02.62, based on PrusaSlicer and
//! Slic3r. KDTreeIndirect.hpp and AABBTreeIndirect.hpp, partition_input.
//! Used for seam candidates, visibility rays and internal bridge guides.
// KDTreeIndirect.hpp and AABBTreeIndirect.hpp use the same lower
// median selection. Its ordering of equal values breaks traversal ties.
pub(crate) fn select_median<T, K: PartialOrd>(
    items: &mut [T],
    coordinate: impl Fn(&T) -> K,
) -> usize {
    debug_assert!(!items.is_empty());
    let mid = (items.len() - 1) / 2;
    let (mut lo, mut hi) = (0, items.len() - 1);
    // Studio's median-of-three quickselect. The two outer samples bound
    // the scan, and the pivot is temporarily parked just below the last.
    while lo < hi {
        let center = (lo + hi) / 2;
        for (a, b) in [(lo, center), (lo, hi), (center, hi)] {
            if coordinate(&items[a]) > coordinate(&items[b]) {
                items.swap(a, b);
            }
        }
        if hi - lo <= 2 {
            break;
        }
        let pivot = coordinate(&items[center]);
        let (mut i, mut j) = (lo, hi - 1);
        items.swap(center, j);
        loop {
            i += 1;
            while coordinate(&items[i]) < pivot {
                i += 1;
            }
            j -= 1;
            while i < j && coordinate(&items[j]) > pivot {
                j -= 1;
            }
            if i >= j {
                break;
            }
            items.swap(i, j);
        }
        items.swap(i, hi - 1);
        match mid.cmp(&i) {
            std::cmp::Ordering::Less => hi = i - 1,
            std::cmp::Ordering::Greater => lo = i + 1,
            std::cmp::Ordering::Equal => break,
        }
    }
    mid
}
