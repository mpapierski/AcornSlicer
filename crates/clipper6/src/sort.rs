// SPDX-License-Identifier: AGPL-3.0-only
//! LLVM libc++ `std::sort`, `__algorithm/sort.h` as shipped in the macOS 26.5 SDK that
//! built Studio v02.09.02.62 (LLVM Project, Apache-2.0 WITH LLVM-exception).
//! Clipper sorts local minima and intersections by Y only, and the order in which
//! equal keys come out decides which ring is emitted first. Neither a stable nor a
//! Rust unstable sort reproduces it, so the branching introsort path is ported whole.

const INSERTION_LIMIT: usize = 24;
const NINTHER_THRESHOLD: usize = 128;

/// `std::sort(v.begin(), v.end(), less)` for a non-arithmetic element type.
pub fn std_sort<T: Copy>(v: &mut [T], less: impl Fn(&T, &T) -> bool) {
    if v.is_empty() {
        return;
    }
    let depth = 2 * v.len().ilog2();
    let last = v.len();
    introsort(v, 0, last, &less, depth, true);
}

fn sort3<T: Copy>(v: &mut [T], x: usize, y: usize, z: usize, c: &impl Fn(&T, &T) -> bool) {
    if !c(&v[y], &v[x]) {
        if !c(&v[z], &v[y]) {
            return;
        }
        v.swap(y, z);
        if c(&v[y], &v[x]) {
            v.swap(x, y);
        }
        return;
    }
    if c(&v[z], &v[y]) {
        v.swap(x, z);
        return;
    }
    v.swap(x, y);
    if c(&v[z], &v[y]) {
        v.swap(y, z);
    }
}

/// `__sort4` and `__sort5` are `__sort3` followed by guarded sinking of the tail.
fn sort_small<T: Copy>(v: &mut [T], first: usize, last: usize, c: &impl Fn(&T, &T) -> bool) {
    sort3(v, first, first + 1, first + 2, c);
    for tail in first + 3..last {
        let mut i = tail;
        while i > first && c(&v[i], &v[i - 1]) {
            v.swap(i - 1, i);
            i -= 1;
        }
    }
}

fn insertion_sort<T: Copy>(v: &mut [T], first: usize, last: usize, c: &impl Fn(&T, &T) -> bool) {
    for i in first + 1..last {
        sink(v, first, i, c);
    }
}

/// Moves `v[i]` left past every greater element, never beyond `first`.
/// The unguarded variant of libc++ relies on `v[first - 1]` being a lower bound, which
/// stops its scan at `first` as well, so one function serves both.
fn sink<T: Copy>(v: &mut [T], first: usize, i: usize, c: &impl Fn(&T, &T) -> bool) -> bool {
    if !c(&v[i], &v[i - 1]) {
        return false;
    }
    let t = v[i];
    let mut j = i;
    loop {
        v[j] = v[j - 1];
        j -= 1;
        if j == first || !c(&t, &v[j - 1]) {
            break;
        }
    }
    v[j] = t;
    true
}

fn insertion_sort_incomplete<T: Copy>(
    v: &mut [T],
    first: usize,
    last: usize,
    c: &impl Fn(&T, &T) -> bool,
) -> bool {
    match last - first {
        0 | 1 => return true,
        2 => {
            if c(&v[last - 1], &v[first]) {
                v.swap(first, last - 1);
            }
            return true;
        }
        3..=5 => {
            sort_small(v, first, last, c);
            return true;
        }
        _ => {}
    }
    sort3(v, first, first + 1, first + 2, c);
    let mut count = 0;
    for i in first + 3..last {
        if sink(v, first, i, c) {
            count += 1;
            if count == 8 {
                return i + 1 == last;
            }
        }
    }
    true
}

fn partition_with_equals_on_right<T: Copy>(
    v: &mut [T],
    begin: usize,
    end: usize,
    c: &impl Fn(&T, &T) -> bool,
) -> (usize, bool) {
    let (mut first, mut last) = (begin, end);
    let pivot = v[begin];
    loop {
        first += 1;
        if !c(&v[first], &pivot) {
            break;
        }
    }
    if begin == first - 1 {
        while first < last {
            last -= 1;
            if c(&v[last], &pivot) {
                break;
            }
        }
    } else {
        loop {
            last -= 1;
            if c(&v[last], &pivot) {
                break;
            }
        }
    }
    let already_partitioned = first >= last;
    while first < last {
        v.swap(first, last);
        loop {
            first += 1;
            if !c(&v[first], &pivot) {
                break;
            }
        }
        loop {
            last -= 1;
            if c(&v[last], &pivot) {
                break;
            }
        }
    }
    let pivot_pos = first - 1;
    v[begin] = v[pivot_pos];
    v[pivot_pos] = pivot;
    (pivot_pos, already_partitioned)
}

fn partition_with_equals_on_left<T: Copy>(
    v: &mut [T],
    begin: usize,
    end: usize,
    c: &impl Fn(&T, &T) -> bool,
) -> usize {
    let (mut first, mut last) = (begin, end);
    let pivot = v[begin];
    if c(&pivot, &v[end - 1]) {
        loop {
            first += 1;
            if c(&pivot, &v[first]) {
                break;
            }
        }
    } else {
        loop {
            first += 1;
            if first >= last || c(&pivot, &v[first]) {
                break;
            }
        }
    }
    if first < last {
        loop {
            last -= 1;
            if !c(&pivot, &v[last]) {
                break;
            }
        }
    }
    while first < last {
        v.swap(first, last);
        loop {
            first += 1;
            if c(&pivot, &v[first]) {
                break;
            }
        }
        loop {
            last -= 1;
            if !c(&pivot, &v[last]) {
                break;
            }
        }
    }
    let pivot_pos = first - 1;
    v[begin] = v[pivot_pos];
    v[pivot_pos] = pivot;
    first
}

fn introsort<T: Copy>(
    v: &mut [T],
    mut first: usize,
    mut last: usize,
    c: &impl Fn(&T, &T) -> bool,
    mut depth: u32,
    mut leftmost: bool,
) {
    loop {
        let len = last - first;
        match len {
            0 | 1 => return,
            2 => {
                if c(&v[last - 1], &v[first]) {
                    v.swap(first, last - 1);
                }
                return;
            }
            3..=5 => return sort_small(v, first, last, c),
            _ if len < INSERTION_LIMIT => return insertion_sort(v, first, last, c),
            _ => {}
        }
        if depth == 0 {
            return heap_sort(&mut v[first..last], c);
        }
        depth -= 1;
        let half = first + len / 2;
        if len > NINTHER_THRESHOLD {
            sort3(v, first, half, last - 1, c);
            sort3(v, first + 1, half - 1, last - 2, c);
            sort3(v, first + 2, half + 1, last - 3, c);
            sort3(v, half - 1, half, half + 1, c);
            v.swap(first, half);
        } else {
            sort3(v, half, first, last - 1, c);
        }
        if !leftmost && !c(&v[first - 1], &v[first]) {
            first = partition_with_equals_on_left(v, first, last, c);
            continue;
        }
        let (i, already_partitioned) = partition_with_equals_on_right(v, first, last, c);
        if already_partitioned {
            let left_sorted = insertion_sort_incomplete(v, first, i, c);
            if insertion_sort_incomplete(v, i + 1, last, c) {
                if left_sorted {
                    return;
                }
                last = i;
                continue;
            } else if left_sorted {
                first = i + 1;
                continue;
            }
        }
        introsort(v, first, i, c, depth, leftmost);
        leftmost = false;
        first = i + 1;
    }
}

/// `__partial_sort(first, last, last)`: make_heap, then sort_heap with Floyd's sift-down.
fn heap_sort<T: Copy>(v: &mut [T], c: &impl Fn(&T, &T) -> bool) {
    for start in (0..=(v.len() - 2) / 2).rev() {
        sift_down(v, start, c);
    }
    for n in (2..=v.len()).rev() {
        pop_heap(&mut v[..n], c);
    }
}

fn larger_child<T: Copy>(v: &[T], child: usize, c: &impl Fn(&T, &T) -> bool) -> usize {
    child + usize::from(child + 1 < v.len() && c(&v[child], &v[child + 1]))
}

fn sift_down<T: Copy>(v: &mut [T], mut start: usize, c: &impl Fn(&T, &T) -> bool) {
    let last_parent = (v.len() - 2) / 2;
    if last_parent < start {
        return;
    }
    let mut child = larger_child(v, 2 * start + 1, c);
    if c(&v[child], &v[start]) {
        return;
    }
    let top = v[start];
    loop {
        v[start] = v[child];
        start = child;
        if last_parent < child {
            break;
        }
        child = larger_child(v, 2 * child + 1, c);
        if c(&v[child], &top) {
            break;
        }
    }
    v[start] = top;
}

/// `std::push_heap`.
pub fn push_heap<T: Copy>(v: &mut [T], c: &impl Fn(&T, &T) -> bool) {
    sift_up(v, v.len() - 1, c);
}

fn sift_up<T: Copy>(v: &mut [T], mut hole: usize, c: &impl Fn(&T, &T) -> bool) {
    if hole == 0 {
        return;
    }
    let mut parent = (hole - 1) / 2;
    if !c(&v[parent], &v[hole]) {
        return;
    }
    let t = v[hole];
    loop {
        v[hole] = v[parent];
        hole = parent;
        if parent == 0 {
            break;
        }
        parent = (parent - 1) / 2;
        if !c(&v[parent], &t) {
            break;
        }
    }
    v[hole] = t;
}

/// `std::pop_heap`: the top goes to the end.
pub fn pop_heap<T: Copy>(v: &mut [T], c: &impl Fn(&T, &T) -> bool) {
    if v.len() < 2 {
        return;
    }
    let last = v.len() - 1;
    let top = v[0];
    let mut hole = 0;
    loop {
        let child = larger_child(v, 2 * hole + 1, c);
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
    sift_up(v, hole, c);
}
