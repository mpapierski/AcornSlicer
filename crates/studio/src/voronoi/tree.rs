// SPDX-License-Identifier: AGPL-3.0-only
//! `std::map` of LLVM libc++, `__tree`, as shipped in the macOS 26.5 SDK (LLVM Project,
//! Apache-2.0 WITH LLVM-exception). The order of the beach line comes from rounded numbers,
//! so where a node lands can depend on the nodes that the search meets.

/// Links of one node. Zero stands for no child, and as a parent for the end.
#[derive(Clone, Copy, Default)]
struct Links {
    left: usize,
    right: usize,
    parent: usize,
    black: bool,
}

pub const END: usize = 0;

/// Nodes keep their index until the tree is dropped.
pub struct Tree<T> {
    /// `links[END].left` is the root.
    links: Vec<Links>,
    values: Vec<T>,
    first: usize,
}

impl<T> Tree<T> {
    pub fn new() -> Self {
        Self { links: vec![Links::default()], values: Vec::new(), first: END }
    }

    pub fn first(&self) -> usize {
        self.first
    }

    pub fn value(&self, node: usize) -> &T {
        &self.values[node - 1]
    }

    pub fn value_mut(&mut self, node: usize) -> &mut T {
        &mut self.values[node - 1]
    }

    fn is_left(&self, node: usize) -> bool {
        self.links[self.links[node].parent].left == node
    }

    pub fn next(&self, mut node: usize) -> usize {
        if self.links[node].right != 0 {
            node = self.links[node].right;
            while self.links[node].left != 0 {
                node = self.links[node].left;
            }
            return node;
        }
        while !self.is_left(node) {
            node = self.links[node].parent;
        }
        self.links[node].parent
    }

    pub fn prev(&self, mut node: usize) -> usize {
        if self.links[node].left != 0 {
            node = self.links[node].left;
            while self.links[node].right != 0 {
                node = self.links[node].right;
            }
            return node;
        }
        while self.is_left(node) {
            node = self.links[node].parent;
        }
        self.links[node].parent
    }

    pub fn lower_bound(&self, value: &T, less: impl Fn(&T, &T) -> bool) -> usize {
        let (mut node, mut result) = (self.links[END].left, END);
        while node != 0 {
            if less(self.value(node), value) {
                node = self.links[node].right;
            } else {
                result = node;
                node = self.links[node].left;
            }
        }
        result
    }

    /// The parent of a new node and whether it goes left; `Err` is an equal node.
    fn find(&self, value: &T, less: &impl Fn(&T, &T) -> bool) -> Result<(usize, bool), usize> {
        let mut parent = END;
        let mut node = self.links[END].left;
        let mut left = true;
        while node != 0 {
            parent = node;
            if less(value, self.value(node)) {
                (left, node) = (true, self.links[node].left);
            } else if less(self.value(node), value) {
                (left, node) = (false, self.links[node].right);
            } else {
                return Err(node);
            }
        }
        Ok((parent, left))
    }

    fn find_near(
        &self,
        hint: usize,
        value: &T,
        less: &impl Fn(&T, &T) -> bool,
    ) -> Result<(usize, bool), usize> {
        if hint == END || less(value, self.value(hint)) {
            let prior = if hint == self.first { hint } else { self.prev(hint) };
            if prior == hint || less(self.value(prior), value) {
                let free = self.links[hint].left == 0;
                return Ok(if free { (hint, true) } else { (prior, false) });
            }
        } else if less(self.value(hint), value) {
            let next = self.next(hint);
            if next == END || less(value, self.value(next)) {
                let free = self.links[hint].right == 0;
                return Ok(if free { (hint, false) } else { (next, true) });
            }
        } else {
            return Err(hint);
        }
        self.find(value, less)
    }

    /// `insert(hint, value)`: the new node, or the equal one that was there.
    pub fn insert(&mut self, hint: usize, value: T, less: impl Fn(&T, &T) -> bool) -> usize {
        let (parent, left) = match self.find_near(hint, &value, &less) {
            Ok(place) => place,
            Err(equal) => return equal,
        };
        let node = self.links.len();
        self.values.push(value);
        self.links.push(Links { parent, ..Links::default() });
        if left {
            self.links[parent].left = node;
        } else {
            self.links[parent].right = node;
        }
        if self.links[self.first].left != 0 {
            self.first = self.links[self.first].left;
        }
        self.balance(node);
        node
    }

    fn rotate_left(&mut self, x: usize) {
        let y = self.links[x].right;
        let inner = self.links[y].left;
        self.links[x].right = inner;
        if inner != 0 {
            self.links[inner].parent = x;
        }
        self.replace(x, y);
        self.links[y].left = x;
        self.links[x].parent = y;
    }

    fn rotate_right(&mut self, x: usize) {
        let y = self.links[x].left;
        let inner = self.links[y].right;
        self.links[x].left = inner;
        if inner != 0 {
            self.links[inner].parent = x;
        }
        self.replace(x, y);
        self.links[y].right = x;
        self.links[x].parent = y;
    }

    /// Puts `y` where `x` hangs.
    fn replace(&mut self, x: usize, y: usize) {
        let parent = self.links[x].parent;
        if self.is_left(x) {
            self.links[parent].left = y;
        } else {
            self.links[parent].right = y;
        }
        if y != 0 {
            self.links[y].parent = parent;
        }
    }

    fn rotate(&mut self, x: usize, left: bool) {
        if left {
            self.rotate_left(x);
        } else {
            self.rotate_right(x);
        }
    }

    fn child(&self, node: usize, left: bool) -> usize {
        if left { self.links[node].left } else { self.links[node].right }
    }

    /// `__tree_balance_after_insert()`.
    fn balance(&mut self, mut x: usize) {
        let root = self.links[END].left;
        self.links[x].black = x == root;
        while x != root && !self.links[self.links[x].parent].black {
            let parent = self.links[x].parent;
            let grandparent = self.links[parent].parent;
            let side = self.is_left(parent);
            let uncle = self.child(grandparent, !side);
            if uncle != 0 && !self.links[uncle].black {
                self.links[parent].black = true;
                self.links[uncle].black = true;
                self.links[grandparent].black = grandparent == root;
                x = grandparent;
                continue;
            }
            if self.is_left(x) != side {
                self.rotate(parent, side);
                x = parent;
            }
            let parent = self.links[x].parent;
            self.links[parent].black = true;
            self.links[grandparent].black = false;
            self.rotate(grandparent, !side);
            break;
        }
    }

    /// `erase()`.
    pub fn remove(&mut self, z: usize) {
        if self.first == z {
            self.first = self.next(z);
        }
        let Links { left, right, .. } = self.links[z];
        let y = if left == 0 || right == 0 { z } else { self.next(z) };
        let x = if self.links[y].left != 0 { self.links[y].left } else { self.links[y].right };
        let mut parent = self.links[y].parent;
        let side = self.is_left(y);
        self.replace(y, x);
        let black = self.links[y].black;
        if y != z {
            if parent == z {
                parent = y;
            }
            self.replace(z, y);
            let Links { left, right, black, .. } = self.links[z];
            self.links[y] = Links { left, right, black, ..self.links[y] };
            for child in [left, right] {
                if child != 0 {
                    self.links[child].parent = y;
                }
            }
        }
        if black {
            self.rebalance(x, parent, side);
        }
    }

    /// The end of `__tree_remove()`: `x`, the child of `parent` on the `left` side or no node,
    /// has one black node too few above it.
    fn rebalance(&mut self, mut x: usize, mut parent: usize, mut left: bool) {
        let is_black = |s: &Self, node: usize| node == 0 || s.links[node].black;
        if x != 0 {
            self.links[x].black = true;
            return;
        }
        while parent != END {
            let mut sibling = self.child(parent, !left);
            if !self.links[sibling].black {
                self.links[sibling].black = true;
                self.links[parent].black = false;
                self.rotate(parent, left);
                sibling = self.child(parent, !left);
            }
            let (near, far) = (self.child(sibling, left), self.child(sibling, !left));
            if is_black(self, near) && is_black(self, far) {
                self.links[sibling].black = false;
                x = parent;
                if !self.links[x].black || self.links[x].parent == END {
                    self.links[x].black = true;
                    return;
                }
                parent = self.links[x].parent;
                left = self.is_left(x);
                continue;
            }
            if is_black(self, far) {
                self.links[near].black = true;
                self.links[sibling].black = false;
                self.rotate(sibling, !left);
                sibling = near;
            }
            self.links[sibling].black = self.links[parent].black;
            self.links[parent].black = true;
            let far = self.child(sibling, !left);
            self.links[far].black = true;
            self.rotate(parent, left);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Tree<u32> {
        fn keys(&self) -> Vec<u32> {
            let mut out = Vec::new();
            let mut node = self.first();
            while node != END {
                out.push(*self.value(node));
                node = self.next(node);
            }
            out
        }

        /// Black nodes on every way down; panics where they differ or two red ones meet.
        fn blackness(&self, node: usize) -> usize {
            if node == 0 {
                return 1;
            }
            let Links { left, right, black, .. } = self.links[node];
            assert!(black || [left, right].iter().all(|&c| c == 0 || self.links[c].black));
            let [a, b] = [left, right].map(|child| self.blackness(child));
            assert_eq!(a, b);
            a + usize::from(black)
        }
    }

    #[test]
    fn the_tree_stays_sorted_and_balanced() {
        let mut tree = Tree::new();
        let mut expected = std::collections::BTreeMap::new();
        let mut random = 1_u32;
        for _ in 0..3000 {
            random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let key = random >> 24;
            if let Some(node) = expected.remove(&key) {
                tree.remove(node);
            } else {
                let hint = tree.lower_bound(&key, |a, b| a < b);
                expected.insert(key, tree.insert(hint, key, |a, b| a < b));
            }
            assert!(tree.keys().iter().eq(expected.keys()));
            tree.blackness(tree.links[END].left);
        }
    }
}
