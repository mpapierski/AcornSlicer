// SPDX-License-Identifier: AGPL-3.0-only
//! Rust port, 2026-12-21, of `std::sort` in LLVM libc++ 21, as shipped with
//! the macOS SDK 26.5 that Bambu Studio v02.09.02.62 was built with
//! (LLVM Project contributors, Apache-2.0 WITH LLVM-exception):
//! `__algorithm/{sort,partial_sort,make_heap,sift_down,pop_heap,push_heap}.h`.
//!
//! The sort is unstable and Studio does not break ties, so the order of equal
//! keys is an observable property of the algorithm. Only the path for
//! comparators that libc++ does not recognise is ported. Arithmetic keys with
//! the default comparator take a different partition, but have no visible ties.

const INSERTION_LIMIT: usize = 24;
const NINTHER_THRESHOLD: usize = 128;

/// Orders `v` exactly as `std::sort(v.begin(), v.end(), less)` does.
pub fn sort_by<T: Copy>(v: &mut [T], less: impl Fn(&T, &T) -> bool) {
    if !v.is_empty() {
        introsort(v, 0, v.len(), &less, 2 * v.len().ilog2(), true);
    }
}

fn sort3<T: Copy>(v: &mut [T], [x, y, z]: [usize; 3], less: &impl Fn(&T, &T) -> bool) {
    if !less(&v[y], &v[x]) {
        if !less(&v[z], &v[y]) {
            return;
        }
        v.swap(y, z);
        if less(&v[y], &v[x]) {
            v.swap(x, y);
        }
        return;
    }
    if less(&v[z], &v[y]) {
        v.swap(x, z);
        return;
    }
    v.swap(x, y);
    if less(&v[z], &v[y]) {
        v.swap(y, z);
    }
}

/// `__sort4` and `__sort5`: each new element sinks into the sorted prefix.
fn sort_small<T: Copy>(v: &mut [T], first: usize, n: usize, less: &impl Fn(&T, &T) -> bool) {
    sort3(v, [first, first + 1, first + 2], less);
    for i in first + 3..first + n {
        let mut j = i;
        while j > first && less(&v[j], &v[j - 1]) {
            v.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// The unguarded variant relies on `v[first - 1]` not exceeding the range, so
/// both variants give the same result.
fn insertion_sort<T: Copy>(v: &mut [T], first: usize, last: usize, less: &impl Fn(&T, &T) -> bool) {
    for i in first + 1..last {
        sink(v, first, i, less);
    }
}

fn sink<T: Copy>(v: &mut [T], first: usize, i: usize, less: &impl Fn(&T, &T) -> bool) -> bool {
    if !less(&v[i], &v[i - 1]) {
        return false;
    }
    let t = v[i];
    let mut j = i;
    while j > first && less(&t, &v[j - 1]) {
        v[j] = v[j - 1];
        j -= 1;
    }
    v[j] = t;
    true
}

/// True when the range ends up sorted, false after eight moved elements.
fn insertion_sort_incomplete<T: Copy>(
    v: &mut [T],
    first: usize,
    last: usize,
    less: &impl Fn(&T, &T) -> bool,
) -> bool {
    match last - first {
        0 | 1 => return true,
        2 => {
            if less(&v[last - 1], &v[first]) {
                v.swap(first, last - 1);
            }
            return true;
        }
        n @ 3..=5 => {
            sort_small(v, first, n, less);
            return true;
        }
        _ => {}
    }
    sort3(v, [first, first + 1, first + 2], less);
    let mut moved = 0;
    for i in first + 3..last {
        if sink(v, first, i, less) {
            moved += 1;
            if moved == 8 {
                return i + 1 == last;
            }
        }
    }
    true
}

/// Elements equal to the pivot go right. Returns the pivot's position and
/// whether the range was partitioned already.
fn partition_right<T: Copy>(
    v: &mut [T],
    begin: usize,
    end: usize,
    less: &impl Fn(&T, &T) -> bool,
) -> (usize, bool) {
    let pivot = v[begin];
    let (mut first, mut last) = (begin + 1, end);
    while less(&v[first], &pivot) {
        first += 1;
    }
    if begin == first - 1 {
        while first < last {
            last -= 1;
            if less(&v[last], &pivot) {
                break;
            }
        }
    } else {
        last -= 1;
        while !less(&v[last], &pivot) {
            last -= 1;
        }
    }
    let partitioned = first >= last;
    while first < last {
        v.swap(first, last);
        first += 1;
        while less(&v[first], &pivot) {
            first += 1;
        }
        last -= 1;
        while !less(&v[last], &pivot) {
            last -= 1;
        }
    }
    v[begin] = v[first - 1];
    v[first - 1] = pivot;
    (first - 1, partitioned)
}

/// Elements equal to the pivot go left. Returns the start of the right part.
fn partition_left<T: Copy>(
    v: &mut [T],
    begin: usize,
    end: usize,
    less: &impl Fn(&T, &T) -> bool,
) -> usize {
    let pivot = v[begin];
    let (mut first, mut last) = (begin + 1, end);
    if less(&pivot, &v[end - 1]) {
        while !less(&pivot, &v[first]) {
            first += 1;
        }
    } else {
        while first < last && !less(&pivot, &v[first]) {
            first += 1;
        }
    }
    if first < last {
        last -= 1;
        while less(&pivot, &v[last]) {
            last -= 1;
        }
    }
    while first < last {
        v.swap(first, last);
        first += 1;
        while !less(&pivot, &v[first]) {
            first += 1;
        }
        last -= 1;
        while less(&pivot, &v[last]) {
            last -= 1;
        }
    }
    v[begin] = v[first - 1];
    v[first - 1] = pivot;
    first
}

fn introsort<T: Copy>(
    v: &mut [T],
    mut first: usize,
    mut last: usize,
    less: &impl Fn(&T, &T) -> bool,
    mut depth: u32,
    mut leftmost: bool,
) {
    loop {
        let len = last - first;
        match len {
            0 | 1 => return,
            2 => {
                if less(&v[last - 1], &v[first]) {
                    v.swap(first, last - 1);
                }
                return;
            }
            3..=5 => return sort_small(v, first, len, less),
            _ => {}
        }
        if len < INSERTION_LIMIT {
            return insertion_sort(v, first, last, less);
        }
        if depth == 0 {
            return heap_sort(&mut v[first..last], less);
        }
        depth -= 1;
        let half = first + len / 2;
        if len > NINTHER_THRESHOLD {
            sort3(v, [first, half, last - 1], less);
            sort3(v, [first + 1, half - 1, last - 2], less);
            sort3(v, [first + 2, half + 1, last - 3], less);
            sort3(v, [half - 1, half, half + 1], less);
            v.swap(first, half);
        } else {
            sort3(v, [half, first, last - 1], less);
        }
        if !leftmost && !less(&v[first - 1], &v[first]) {
            first = partition_left(v, first, last, less);
            continue;
        }
        let (pivot, partitioned) = partition_right(v, first, last, less);
        if partitioned {
            let left = insertion_sort_incomplete(v, first, pivot, less);
            if insertion_sort_incomplete(v, pivot + 1, last, less) {
                if left {
                    return;
                }
                last = pivot;
                continue;
            } else if left {
                // Studio's compiled code keeps `leftmost` here.
                first = pivot + 1;
                continue;
            }
        }
        introsort(v, first, pivot, less, depth, leftmost);
        leftmost = false;
        first = pivot + 1;
    }
}

/// `__partial_sort` with `middle == last`.
fn heap_sort<T: Copy>(v: &mut [T], less: &impl Fn(&T, &T) -> bool) {
    let n = v.len();
    for start in (0..=(n - 2) / 2).rev() {
        sift_down(v, start, less);
    }
    for n in (2..=n).rev() {
        pop_heap(&mut v[..n], less);
    }
}

fn greater_child<T: Copy>(v: &[T], parent: usize, less: &impl Fn(&T, &T) -> bool) -> usize {
    let child = 2 * parent + 1;
    child + usize::from(child + 1 < v.len() && less(&v[child], &v[child + 1]))
}

fn sift_down<T: Copy>(v: &mut [T], mut start: usize, less: &impl Fn(&T, &T) -> bool) {
    let last_parent = (v.len() - 2) / 2;
    let mut child = greater_child(v, start, less);
    if less(&v[child], &v[start]) {
        return;
    }
    let top = v[start];
    loop {
        v[start] = v[child];
        start = child;
        if last_parent < child {
            break;
        }
        child = greater_child(v, child, less);
        if less(&v[child], &top) {
            break;
        }
    }
    v[start] = top;
}

fn pop_heap<T: Copy>(v: &mut [T], less: &impl Fn(&T, &T) -> bool) {
    let last = v.len() - 1;
    let top = v[0];
    // __floyd_sift_down
    let mut hole = 0;
    loop {
        let child = greater_child(v, hole, less);
        v[hole] = v[child];
        hole = child;
        if child > (v.len() - 2) / 2 {
            break;
        }
    }
    if hole == last {
        v[hole] = top;
        return;
    }
    v[hole] = v[last];
    v[last] = top;
    // __sift_up
    let t = v[hole];
    while hole > 0 && less(&v[(hole - 1) / 2], &t) {
        v[hole] = v[(hole - 1) / 2];
        hole = (hole - 1) / 2;
    }
    v[hole] = t;
}
