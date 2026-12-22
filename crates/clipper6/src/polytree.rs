// SPDX-License-Identifier: AGPL-3.0-only
//! `PolyTree` of Clipper 6 as modified for libslic3r: Bambu Studio v02.09.02.62,
//! src/clipper/clipper.{hpp,cpp} (Angus Johnson, Boost Software License 1.0; Prusa
//! Research; Bambu Lab). Nodes live in one arena, in the order Clipper finished them.
use crate::clipper::{Path, Paths};
use crate::point::Point;

#[derive(Clone, Debug, PartialEq)]
pub struct PolyNode<P = Point> {
    pub contour: Path<P>,
    /// Indices into the tree, in output order.
    pub childs: Vec<usize>,
    /// `None` for a child of the root.
    pub parent: Option<usize>,
    /// Position in the parent's childs.
    pub(crate) index: usize,
    pub is_open: bool,
}

impl<P> Default for PolyNode<P> {
    fn default() -> Self {
        Self {
            contour: Vec::new(),
            childs: Vec::new(),
            parent: None,
            index: 0,
            is_open: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PolyTree<P = Point> {
    pub(crate) nodes: Vec<PolyNode<P>>,
    childs: Vec<usize>,
}

impl<P> Default for PolyTree<P> {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            childs: Vec::new(),
        }
    }
}

impl<P: Clone> PolyTree<P> {
    /// Outermost nodes, in output order.
    pub fn childs(&self) -> &[usize] {
        &self.childs
    }

    pub fn node(&self, node: usize) -> &PolyNode<P> {
        &self.nodes[node]
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.childs.clear();
    }

    pub fn get_first(&self) -> Option<usize> {
        self.childs.first().copied()
    }

    /// Next node of a depth-first traversal.
    pub fn get_next(&self, node: usize) -> Option<usize> {
        if let Some(&child) = self.nodes[node].childs.first() {
            return Some(child);
        }
        let mut node = Some(node);
        while let Some(i) = node {
            let PolyNode { parent, index, .. } = self.nodes[i];
            let siblings = parent.map_or(&self.childs, |p| &self.nodes[p].childs);
            if let Some(&next) = siblings.get(index + 1) {
                return Some(next);
            }
            node = parent;
        }
        None
    }

    /// A contour delimits a hole if it has an odd number of parent loops.
    pub fn is_hole(&self, node: usize) -> bool {
        let mut result = false;
        let mut parent = self.nodes[node].parent;
        while let Some(p) = parent {
            result = !result;
            parent = self.nodes[p].parent;
        }
        result
    }

    /// Number of contours, without the hidden outer polygon of a negative offset.
    pub fn total(&self) -> usize {
        match self.childs.first() {
            Some(&first) if first != 0 => self.nodes.len() - 1,
            _ => self.nodes.len(),
        }
    }

    pub(crate) fn add_child(&mut self, parent: Option<usize>, child: usize) {
        let childs = match parent {
            Some(p) => &mut self.nodes[p].childs,
            None => &mut self.childs,
        };
        let index = childs.len();
        childs.push(child);
        self.nodes[child].parent = parent;
        self.nodes[child].index = index;
    }

    /// Drops the rectangle around a negative offset, or everything if it has no holes.
    pub fn remove_outermost_polygon(&mut self) {
        if let [outer] = self.childs[..]
            && !self.nodes[outer].childs.is_empty()
        {
            self.childs.clear();
            for child in std::mem::take(&mut self.nodes[outer].childs) {
                self.add_child(None, child);
            }
        } else {
            self.clear();
        }
    }

    fn depth_first(&self) -> impl Iterator<Item = &PolyNode<P>> {
        std::iter::successors(self.get_first(), |&node| self.get_next(node)).map(|n| &self.nodes[n])
    }

    /// `PolyTreeToPaths`: open and closed contours, depth first.
    pub fn to_paths(&self) -> Paths<P> {
        self.depth_first()
            .map(|node| node.contour.clone())
            .filter(|c| !c.is_empty())
            .collect()
    }

    /// `ClosedPathsFromPolyTree`.
    pub fn closed_paths(&self) -> Paths<P> {
        let closed = self
            .depth_first()
            .filter(|node| !node.is_open && !node.contour.is_empty());
        closed.map(|node| node.contour.clone()).collect()
    }

    /// `OpenPathsFromPolyTree`: open paths are top level only.
    pub fn open_paths(&self) -> Paths<P> {
        let open = self
            .childs
            .iter()
            .map(|&child| &self.nodes[child])
            .filter(|node| node.is_open);
        open.map(|node| node.contour.clone()).collect()
    }
}
