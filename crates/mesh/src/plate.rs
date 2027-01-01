//! The build plate: objects placed on a printer bed.

use crate::{Aabb, Mesh, ObjectFrame, Vec3};
use std::sync::Arc;
use studio::arrange::Bed;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId(pub u64);

#[derive(Clone, Debug)]
pub struct PlateObject {
    pub id: ObjectId,
    pub name: String,
    /// Mesh in its own coordinates, shared so renderers can cache by pointer.
    pub mesh: Arc<Mesh>,
    /// Bounds of `mesh` in its own coordinates.
    pub local_bounds: Aabb,
    /// Where the mesh goes on the bed. An `f32` cannot hold the slicer's 1e-5 mm units across it.
    /// There is no height, see `z()`.
    pub offset: [f64; 2],
    pub visible: bool,
}

impl PlateObject {
    /// What lifts or lowers the mesh onto the bed. Studio moves every object there before it
    /// slices (`ModelObject::ensure_on_bed()`), whatever heights its file has.
    pub fn z(&self) -> f32 {
        0. - self.local_bounds.min[2]
    }

    /// From the coordinates of the mesh to those of the bed.
    pub fn translation(&self) -> Vec3 {
        let [x, y] = self.offset.map(|mm| mm as f32);
        [x, y, self.z()]
    }

    pub fn world_bounds(&self) -> Aabb {
        self.local_bounds.translated(self.translation())
    }

    /// Where Studio's arranger puts this object if it is alone on the bed. Studio also turns
    /// some that are about as long as the bed (`studio::arrange::place`), but an object has no
    /// angle.
    fn centered(&self, bed: Bed) -> Option<[f64; 2]> {
        let frame = ObjectFrame::new(self.local_bounds);
        let [x, y, _] = frame.center();
        studio::arrange::center(&self.mesh.surface().vertices, [x, y], bed)
    }

    pub fn size(&self) -> Vec3 {
        self.local_bounds.size()
    }

    pub fn triangle_count(&self) -> usize {
        self.mesh.triangle_count()
    }
}

/// A rectangular bed from (0,0) to `bed_size` in X/Y, with objects on it.
#[derive(Clone, Debug)]
pub struct Plate {
    pub bed_size: [f32; 2],
    /// Where an object alone on the bed must not go, in mm: the corners of rectangles, four each.
    pub excluded: Vec<[f64; 2]>,
    /// The reach of the print head in mm, if the objects are printed one by one. Studio then
    /// arranges them in another way.
    pub clearance: Option<f32>,
    /// Gap kept between neighbouring objects when arranging, in mm.
    pub spacing: f32,
    objects: Vec<PlateObject>,
    next_id: u64,
}

impl Default for Plate {
    fn default() -> Self {
        Self::new([220.0, 220.0])
    }
}

impl Plate {
    pub fn new(bed_size: [f32; 2]) -> Self {
        Self {
            bed_size,
            excluded: Vec::new(),
            clearance: None,
            spacing: 5.0,
            objects: Vec::new(),
            next_id: 1,
        }
    }

    pub fn objects(&self) -> &[PlateObject] {
        &self.objects
    }

    pub fn get(&self, id: ObjectId) -> Option<&PlateObject> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut PlateObject> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    pub fn bed_center(&self) -> Vec3 {
        [self.bed_size[0] * 0.5, self.bed_size[1] * 0.5, 0.0]
    }

    /// Adds a mesh and re-arranges all objects in a grid.
    /// Empty meshes are rejected.
    pub fn add(&mut self, name: impl Into<String>, mesh: Mesh) -> Option<ObjectId> {
        let local_bounds = mesh.bounds()?;
        let id = ObjectId(self.next_id);
        self.next_id += 1;
        self.objects.push(PlateObject {
            id,
            name: name.into(),
            mesh: Arc::new(mesh),
            local_bounds,
            offset: [0.0; 2],
            visible: true,
        });
        self.arrange();
        Some(id)
    }

    /// Place another instance of the same immutable mesh.
    pub fn duplicate(&mut self, source: ObjectId) -> Option<ObjectId> {
        let mut copy = self.get(source)?.clone();
        let id = ObjectId(self.next_id);
        self.next_id += 1;
        copy.id = id;
        copy.name.push_str(" copy");
        copy.visible = true;
        self.objects.push(copy);
        self.arrange();
        Some(id)
    }

    pub fn remove(&mut self, id: ObjectId) -> Option<PlateObject> {
        let ix = self.objects.iter().position(|o| o.id == id)?;
        Some(self.objects.remove(ix))
    }

    pub fn set_visible(&mut self, id: ObjectId, visible: bool) {
        if let Some(o) = self.get_mut(id) {
            o.visible = visible;
        }
    }

    /// Places the objects in a square-ish grid centred on the bed.
    ///
    /// An object alone on the bed goes where Studio puts it, if it fits. Cells are as large as
    /// the largest footprint plus `spacing`, so nothing overlaps. Objects keep their insertion
    /// order, row by row.
    pub fn arrange(&mut self) {
        let n = self.objects.len();
        if n == 0 {
            return;
        }
        // Beds are whole micrometres, which an `f32` need not hold.
        let size = self.bed_size.map(|mm| (f64::from(mm) * 1000.).round() / 1000.);
        let bed = Bed { size, excluded: &self.excluded, clearance: self.clearance };
        if let [object] = &mut self.objects[..]
            && let Some(offset) = object.centered(bed)
        {
            object.offset = offset;
            return;
        }
        let cols = (n as f32).sqrt().ceil() as usize;
        let rows = n.div_ceil(cols);
        let (mut cell_w, mut cell_d) = (0.0f32, 0.0f32);
        for o in &self.objects {
            let s = o.size();
            cell_w = cell_w.max(s[0]);
            cell_d = cell_d.max(s[1]);
        }
        cell_w += self.spacing;
        cell_d += self.spacing;
        let [cx, cy, _] = self.bed_center();
        let origin_x = cx - cell_w * cols as f32 * 0.5;
        // First row at the back (+Y) so the reading order matches the tree.
        let origin_y = cy + cell_d * rows as f32 * 0.5;
        for (i, o) in self.objects.iter_mut().enumerate() {
            let (row, col) = (i / cols, i % cols);
            let target_x = origin_x + cell_w * (col as f32 + 0.5);
            let target_y = origin_y - cell_d * (row as f32 + 0.5);
            let c = o.local_bounds.center();
            o.offset = [target_x - c[0], target_y - c[1]].map(f64::from);
        }
    }

    /// Bounds of all visible objects.
    pub fn visible_bounds(&self) -> Option<Aabb> {
        self.objects
            .iter()
            .filter(|o| o.visible)
            .map(|o| o.world_bounds())
            .reduce(|a, b| a.union(&b))
    }

    /// Nearest visible object whose world bounds the ray hits.
    pub fn pick(&self, origin: Vec3, dir: Vec3) -> Option<ObjectId> {
        self.objects
            .iter()
            .filter(|o| o.visible)
            .filter_map(|o| Some((o.world_bounds().ray_hit(origin, dir)?, o.id)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlap(a: &Aabb, b: &Aabb) -> bool {
        (0..2).all(|i| a.min[i] < b.max[i] && b.min[i] < a.max[i])
    }

    #[test]
    fn drops_to_bed_and_centres_single_object() {
        let mut plate = Plate::new([200.0, 200.0]);
        // One below the bed gets lifted.
        let low = plate.add("low", Mesh::cuboid([0.0, 0.0, -7.5], [1.0, 1.0, 2.5])).unwrap();
        let b = plate.get(low).unwrap().world_bounds();
        assert_eq!([b.min[2], b.max[2]], [0.0, 10.0]);
        plate.remove(low);
        let id = plate
            .add("cube", Mesh::cuboid([-5.0, -5.0, 12.0], [5.0, 5.0, 22.0]))
            .unwrap();
        let b = plate.get(id).unwrap().world_bounds();
        assert_eq!([b.min[2], b.max[2]], [0.0, 10.0]);
        // As Studio puts it on such a bed.
        assert_eq!(plate.get(id).unwrap().offset, [100.00000000000001; 2]);
    }

    /// The offset comes from Bambu Studio 02.09.02.62.
    #[test]
    fn centres_on_a_bed_that_a_float_cannot_hold() {
        let mut plate = Plate::new([168.9, 391.3]);
        let id = plate.add("cube", Mesh::cuboid([0.; 3], [10.; 3])).unwrap();
        assert_eq!(plate.get(id).unwrap().offset, [79.45001, 190.65001]);
    }

    #[test]
    fn arranges_without_overlap() {
        let mut plate = Plate::default();
        for i in 0..7 {
            let s = 10.0 + i as f32 * 3.0;
            plate.add(format!("o{i}"), Mesh::cuboid([0.0; 3], [s, s * 0.5, s]));
        }
        let objs = plate.objects();
        for (i, a) in objs.iter().enumerate() {
            assert_eq!(a.world_bounds().min[2], 0.0);
            for b in &objs[i + 1..] {
                assert!(!overlap(&a.world_bounds(), &b.world_bounds()), "{} overlaps {}", a.name, b.name);
            }
        }
        let all = plate.visible_bounds().unwrap();
        let c = all.center();
        assert!((c[0] - 110.0).abs() < 20.0 && (c[1] - 110.0).abs() < 20.0);
    }

    #[test]
    fn remove_hide_and_pick() {
        let mut plate = Plate::default();
        let a = plate.add("a", Mesh::cuboid([0.0; 3], [10.0; 3])).unwrap();
        let b = plate.add("b", Mesh::cuboid([0.0; 3], [10.0; 3])).unwrap();
        let ca = plate.get(a).unwrap().world_bounds().center();
        assert_eq!(plate.pick([ca[0], ca[1], 100.0], [0.0, 0.0, -1.0]), Some(a));
        plate.set_visible(a, false);
        assert_eq!(plate.pick([ca[0], ca[1], 100.0], [0.0, 0.0, -1.0]), None);
        assert!(plate.remove(b).is_some());
        assert_eq!(plate.objects().len(), 1);
        assert!(plate.add("empty", Mesh::new()).is_none());
    }
}
