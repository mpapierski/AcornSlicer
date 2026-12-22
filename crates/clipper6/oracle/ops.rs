// SPDX-License-Identifier: AGPL-3.0-only
//! Runs one case of the operation stream that `harness.cpp` describes. Shared by the
//! `oracle` example and the golden vectors test.
use clipper6::clipper::*;
use clipper6::clipper_z_utils::*;
use clipper6::shortest_path::{chain_points, chain_segments_greedy_constrained_reversals};
use clipper6::*;
use clipper6::{ex_polygon, multi_point, polygon};

struct In<'a>(&'a [i32]);

impl In<'_> {
    fn i(&mut self) -> i32 {
        let (&first, rest) = self.0.split_first().expect("truncated case");
        self.0 = rest;
        first
    }

    fn b(&mut self) -> bool {
        self.i() != 0
    }

    fn f(&mut self) -> f32 {
        f32::from_bits(self.i() as u32)
    }

    fn d(&mut self) -> f64 {
        let low = u64::from(self.i() as u32);
        f64::from_bits(low | u64::from(self.i() as u32) << 32)
    }

    fn list<T>(&mut self, mut item: impl FnMut(&mut Self) -> T) -> Vec<T> {
        (0..self.i()).map(|_| item(self)).collect()
    }

    fn p(&mut self) -> Point {
        Point {
            x: self.i(),
            y: self.i(),
        }
    }

    fn path(&mut self) -> Path {
        self.list(Self::p)
    }

    fn paths(&mut self) -> Paths {
        self.list(Self::path)
    }

    fn polygons(&mut self) -> Polygons {
        self.list(|i| i.path().into())
    }

    fn polylines(&mut self) -> Polylines {
        self.list(|i| i.path().into())
    }

    fn ex(&mut self) -> ExPolygon {
        let mut contours = self.polygons();
        let holes = contours.split_off(1);
        ExPolygon {
            contour: contours.remove(0),
            holes,
        }
    }

    fn exs(&mut self) -> ExPolygons {
        self.list(Self::ex)
    }

    fn zpaths(&mut self) -> Paths<ZPoint> {
        self.list(|i| {
            i.list(|i| ZPoint {
                x: i.i(),
                y: i.i(),
                z: i.i(),
            })
        })
    }

    fn clip_type(&mut self) -> ClipType {
        use ClipType::*;
        [Intersection, Union, Difference, Xor][self.i() as usize]
    }

    fn fill(&mut self) -> PolyFillType {
        use PolyFillType::*;
        [EvenOdd, NonZero, Positive, Negative][self.i() as usize]
    }

    fn join(&mut self) -> JoinType {
        [JoinType::Square, JoinType::Round, JoinType::Miter][self.i() as usize]
    }

    fn end(&mut self) -> EndType {
        use EndType::*;
        [ClosedPolygon, ClosedLine, OpenButt, OpenSquare, OpenRound][self.i() as usize]
    }

    fn safety(&mut self) -> ApplySafetyOffset {
        if self.b() {
            ApplySafetyOffset::Yes
        } else {
            ApplySafetyOffset::No
        }
    }
}

#[derive(Default)]
struct Out(Vec<i32>);

impl Out {
    fn i(&mut self, v: impl TryInto<i64>) {
        self.0.push(v.try_into().unwrap_or(-1) as i32);
    }

    fn b(&mut self, v: bool) {
        self.0.push(i32::from(v));
    }

    fn d(&mut self, v: f64) {
        self.0
            .extend([v.to_bits() as i32, (v.to_bits() >> 32) as i32]);
    }

    fn p(&mut self, p: Point) {
        self.0.extend([p.x, p.y]);
    }

    fn path(&mut self, path: &[Point]) {
        self.i(path.len());
        path.iter().for_each(|&p| self.p(p));
    }

    fn paths(&mut self, paths: &(impl PathsProvider + ?Sized)) {
        let paths = paths.paths();
        self.i(paths.len());
        paths.into_iter().for_each(|p| self.path(p));
    }

    fn lines(&mut self, lines: &[Line]) {
        self.i(lines.len());
        lines
            .iter()
            .for_each(|l| self.0.extend([l.a.x, l.a.y, l.b.x, l.b.y]));
    }

    fn exs(&mut self, exs: &[ExPolygon]) {
        self.i(exs.len());
        exs.iter().for_each(|ex| self.paths(ex));
    }

    fn log_exs(&mut self, exs: ExPolygons) -> ExPolygons {
        self.exs(&exs);
        exs
    }

    fn log_paths(&mut self, paths: Polygons) -> Polygons {
        self.paths(&paths);
        paths
    }

    fn bbox(&mut self, b: &BoundingBox) {
        self.p(b.min);
        self.p(b.max);
        self.b(b.defined);
    }

    fn childs(&mut self, tree: &PolyTree, childs: &[usize]) {
        self.i(childs.len());
        for &child in childs {
            let node = tree.node(child);
            self.b(node.is_open);
            self.b(tree.is_hole(child));
            self.path(&node.contour);
            self.childs(tree, &node.childs);
        }
    }

    fn tree(&mut self, tree: &PolyTree) {
        self.i(tree.total());
        self.childs(tree, tree.childs());
    }

    fn zpath(&mut self, path: &[ZPoint]) {
        self.i(path.len());
        path.iter().for_each(|p| self.0.extend([p.x, p.y, p.z]));
    }

    fn zchilds(&mut self, tree: &PolyTree<ZPoint>, childs: &[usize]) {
        self.i(childs.len());
        for &child in childs {
            let node = tree.node(child);
            self.b(node.is_open);
            self.zpath(&node.contour);
            self.zchilds(tree, &node.childs);
        }
    }
}

fn slices<P>(paths: &[Vec<P>]) -> impl Iterator<Item = &[P]> {
    paths.iter().map(Vec::as_slice)
}

/// Output of the case, without the leading number of words.
pub fn run(case: &[i32]) -> Vec<i32> {
    let mut input = In(case);
    let mut out = Out::default();
    run_op(&mut input, &mut out);
    out.0
}

fn run_op(i: &mut In, o: &mut Out) {
    let op = i.i();
    match op {
        1 | 2 => clipper(op, i, o),
        3 => clipper_z(i, o),
        4 => clipper_offset(i, o),
        5 => simplify_clean(i, o),
        6 => {
            let mut tag = -1;
            let mut items = i.list(|i| {
                tag += 1;
                (i.i(), tag)
            });
            sort::std_sort(&mut items, |a, b| a.0 > b.0);
            o.0.extend(items.iter().map(|item| item.1));
        }
        20 => offsets(i, o),
        21 => {
            let (mut d1, mut d2, jt, miter) = (i.f(), i.f(), i.join(), i.d());
            let p = i.exs();
            o.paths(&offset2_with(&p, d1, d2, jt, miter));
            o.exs(&offset2_ex_with(&p, d1, d2, jt, miter));
            (d1, d2) = (d1.abs(), d2.abs());
            let ps = ex_polygon::to_polygons(&p);
            o.paths(&closing_with(&ps, d1, d2, jt, miter));
            o.exs(&closing_ex_with(&ps, d1, d2, jt, miter));
            o.paths(&opening_with(&ps, d1, d2, jt, miter));
            o.paths(&opening_with(&p, d1, d2, jt, miter));
            o.exs(&closing_ex_expolygons(&p, d1));
            o.exs(&opening_ex(&p, d1));
            o.paths(&union_safety_offset(&ps));
            o.exs(&union_safety_offset_ex(&p));
        }
        22 => booleans(i, o),
        23 => {
            let fill = i.fill();
            let (ea, eb) = (i.exs(), i.exs());
            let (pa, pb) = (ex_polygon::to_polygons(&ea), ex_polygon::to_polygons(&eb));
            o.paths(&union_(&pa));
            o.paths(&union_(&ea));
            o.paths(&union_fill(&pa, fill));
            o.paths(&union_both(&pa, &pb));
            if let Some(clip) = eb.first() {
                o.paths(&union_with_clip(&pa, clip));
            }
            o.exs(&union_ex_fill(&pa, fill));
            o.exs(&union_ex(&ea));
            o.exs(&union_ex_with_clip(&ea, &pb));
            o.exs(&union_ex_both(&ea, &eb));
        }
        24 => {
            let p = i.polygons();
            o.paths(&clipper_utils::simplify_polygons(&p, false));
            o.paths(&clipper_utils::simplify_polygons(&p, true));
            o.exs(&simplify_polygons_ex(&p, false));
            o.exs(&simplify_polygons_ex(&p, true));
            let paths: Paths = p.iter().map(|q| q.points.clone()).collect();
            o.exs(&clipper_paths_to_ex_polygons(&paths, false));
            o.exs(&clipper_paths_to_ex_polygons(&paths, true));
            o.paths(&top_level_islands(&p));
        }
        25 => {
            let p = i.polygons();
            o.tree(&union_pt(&p));
            o.paths(&union_pt_chained_outside_in(&p));
        }
        26 => open_paths(i, o),
        27 => {
            let (s, c) = (i.polygons(), i.polygons());
            o.paths(&diff_pl_closed(&s, &c));
            o.paths(&intersection_pl_closed(&s, &c));
        }
        28 => {
            let (delta, jt, miter, et) = (i.f(), i.join(), i.d(), i.end());
            let s = i.polylines();
            o.paths(&offset_polylines_with(&s, delta, jt, miter, et));
            o.paths(&offset_polylines(&s[0], delta));
            o.paths(&contour_to_polygons(&s, delta, jt, miter));
        }
        29 => {
            let (miter, outer, e) = (i.d(), i.b(), i.ex());
            let deltas: Vec<Vec<f32>> = e
                .contours()
                .map(|c| c.points.iter().map(|_| i.f()).collect())
                .collect();
            o.path(&mittered_offset_path_scaled(
                &e.contour.points,
                &deltas[0],
                miter,
            ));
            if outer {
                o.paths(&variable_offset_outer(&e, &deltas, miter));
                o.exs(&variable_offset_outer_ex(&e, &deltas, miter));
            } else {
                o.paths(&variable_offset_inner(&e, &deltas, miter));
                o.exs(&variable_offset_inner_ex(&e, &deltas, miter));
            }
        }
        30 => {
            let bbox = BoundingBox {
                min: i.p(),
                max: i.p(),
                defined: false,
            };
            let (entire, e) = (i.b(), i.exs());
            let p = ex_polygon::to_polygons(&e);
            o.paths(&clip_clipper_polygons_with_subject_bbox(&p, &bbox, false));
            o.paths(&clip_clipper_polygons_with_subject_bbox(&e, &bbox, entire));
            o.path(&clip_clipper_polygon_with_subject_bbox(
                &p[0].points,
                &bbox,
                entire,
            ));
        }
        40 => polygon_op(i, o),
        41 => polygon_lists(i, o),
        42 => {
            for ps in i.path().as_chunks::<4>().0 {
                let (a, b) = (Line::new(ps[0], ps[1]), Line::new(ps[2], ps[3]));
                let x = a.intersection(&b);
                o.b(x.is_some());
                if let Some(x) = x {
                    o.p(x);
                }
                o.d(a.length());
                o.d(a.distance_to_squared(b.a));
                o.d(a.distance_to(b.b));
                o.d(a.distance_to_infinite_squared(b.a));
                o.p(a.projection(b.a));
                o.d(b.a.ccw(a.a, a.b));
            }
        }
        50 => {
            let start = (i.b(), i.p());
            let start = start.0.then_some(start.1);
            let (points, ends) = (i.path(), i.path());
            let could_reverse: Vec<bool> = (0..ends.len() / 2).map(|_| i.b()).collect();
            chain_points(&points, start)
                .into_iter()
                .for_each(|idx| o.i(idx));
            let chain = chain_segments_greedy_constrained_reversals(
                |idx, first| ends[2 * idx + usize::from(!first)],
                |idx| could_reverse[idx],
                ends.len() / 2,
                start,
            );
            for (idx, reverse) in chain {
                o.i(idx);
                o.b(reverse);
            }
        }
        51 => {
            let (mut base, e) = (i.i(), i.exs());
            for open in [false, true] {
                let ps = expolygons_to_zpaths(&e, &mut base, open);
                o.i(ps.len());
                for p in ps {
                    o.zpath(&p);
                    o.path(&from_zpath(&p, true));
                    o.path(&from_zpath(&p, false));
                }
            }
            o.i(base);
        }
        60 => layer_chain(i, o),
        _ => panic!("unknown operation {op}"),
    }
}

fn clipper(op: i32, i: &mut In, o: &mut Out) {
    let (mut ct, sft, cft) = (i.clip_type(), i.fill(), i.fill());
    let mut c = Clipper::new();
    c.reverse_solution(i.b());
    c.strictly_simple(i.b());
    c.preserve_collinear(i.b());
    o.b(c.add_paths(slices(&i.paths()), PolyType::Subject, true));
    o.b(c.add_paths(slices(&i.paths()), PolyType::Clip, true));
    if op == 1 {
        use ClipType::*;
        for _ in 0..2 {
            let mut solution = Paths::new();
            o.b(c.execute(ct, &mut solution, sft, cft));
            o.paths(&solution);
            ct = match ct {
                Intersection => Union,
                Union => Difference,
                Difference => Xor,
                Xor => Intersection,
            };
        }
        return;
    }
    let r = c.get_bounds();
    o.0.extend([r.left, r.top, r.right, r.bottom]);
    o.b(c.add_paths(slices(&i.paths()), PolyType::Subject, false));
    let mut solution = PolyTree::default();
    o.b(c.execute_tree(ct, &mut solution, sft, cft));
    o.tree(&solution);
    o.i(std::iter::successors(solution.get_first(), |&n| solution.get_next(n)).count());
    o.paths(&solution.to_paths());
    o.paths(&solution.closed_paths());
    o.paths(&solution.open_paths());
}

fn clipper_z(i: &mut In, o: &mut Out) {
    let (ct, sft, cft) = (i.clip_type(), i.fill(), i.fill());
    let mut log: Vec<ZPoint> = Vec::new();
    let mut visitor = ClipperZIntersectionVisitor::default();
    let mut solution = PolyTree::default();
    let ok;
    {
        let mut c = Clipper::<ZPoint>::new();
        c.reverse_solution(i.b());
        c.strictly_simple(i.b());
        let mode = i.i();
        c.add_paths(slices(&i.zpaths()), PolyType::Subject, true);
        c.add_paths(slices(&i.zpaths()), PolyType::Clip, true);
        c.add_paths(slices(&i.zpaths()), PolyType::Subject, false);
        if mode == 0 {
            c.z_fill_function(|a, b, c, d, pt| {
                log.extend([*a, *b, *c, *d, *pt]);
                pt.z = -((log.len() / 5) as i32);
            });
        } else {
            c.z_fill_function(|a, b, c, d, pt| visitor.visit(a, b, c, d, pt));
        }
        ok = c.execute_tree(ct, &mut solution, sft, cft);
    }
    o.b(ok);
    o.zchilds(&solution, solution.childs());
    o.zpath(&log);
    o.i(visitor.intersections.len());
    visitor
        .intersections
        .iter()
        .for_each(|&(a, b)| o.0.extend([a, b]));
}

fn clipper_offset(i: &mut In, o: &mut Out) {
    let mut co = ClipperOffset::new(i.d(), i.d(), i.d());
    let (delta, delta2) = (i.d(), i.d());
    for _ in 0..i.i() {
        let (jt, et) = (i.join(), i.end());
        co.add_path(&i.path(), jt, et);
    }
    let (mut paths, mut tree) = (Paths::new(), PolyTree::default());
    co.execute(&mut paths, delta);
    o.paths(&paths);
    co.execute_tree(&mut tree, delta);
    o.tree(&tree);
    co.execute(&mut paths, delta2);
    o.paths(&paths);
}

fn simplify_clean(i: &mut In, o: &mut Out) {
    let (fill, distance, points, mut paths) = (i.fill(), i.d(), i.path(), i.paths());
    o.paths(&clipper::simplify_polygons(slices(&paths), fill));
    for path in &paths {
        o.paths(&simplify_polygon(path, fill));
        o.path(&clean_polygon(path, distance));
        o.d(area(path));
        o.b(orientation(path));
        points
            .iter()
            .for_each(|p| o.0.push(point_in_polygon(p, path)));
    }
    o.paths(&clean_polygons(&paths, distance));
    reverse_paths(&mut paths);
    o.paths(&paths);
}

fn offsets(i: &mut In, o: &mut Out) {
    fn both(p: &(impl Offset + ?Sized), args: (f32, JoinType, f64), o: &mut Out) {
        o.paths(&offset_with(p, args.0, args.1, args.2));
        o.exs(&offset_ex_with(p, args.0, args.1, args.2));
    }
    let kind = i.i();
    let args = (i.f(), i.join(), i.d());
    match kind {
        0 => both(&i.polygons()[0], args, o),
        1 => both(&i.polygons(), args, o),
        2 => both(&i.exs()[0], args, o),
        _ => both(&i.exs(), args, o),
    }
}

fn booleans(i: &mut In, o: &mut Out) {
    let (sub_ex, clip_ex, safety) = (i.b(), i.b(), i.safety());
    let (es, ec) = (i.exs(), i.exs());
    let (ps, pc) = (ex_polygon::to_polygons(&es), ex_polygon::to_polygons(&ec));
    if sub_ex && clip_ex {
        o.paths(&diff(&es, &ec, safety));
        o.paths(&intersection(&es, &ec, safety));
        o.exs(&diff_ex(&es, &ec, safety));
        o.exs(&intersection_ex(&es, &ec, safety));
        o.exs(&diff_clipped_ex(&es, &ec, safety));
        o.exs(&xor_ex(&es, &ec, safety));
    } else if sub_ex {
        o.paths(&diff(&es, &pc, safety));
        o.paths(&intersection(&es, &pc, safety));
        o.exs(&diff_ex(&es, &pc, safety));
        o.exs(&intersection_ex(&es, &pc, safety));
        o.exs(&diff_clipped_ex(&es, &pc, safety));
    } else if clip_ex {
        o.paths(&diff(&ps, &ec, safety));
        o.exs(&diff_ex(&ps, &ec, safety));
        o.exs(&intersection_ex(&ps, &ec, safety));
    } else {
        o.paths(&diff(&ps, &pc, safety));
        o.paths(&intersection(&ps, &pc, safety));
        o.exs(&diff_ex(&ps, &pc, safety));
        o.exs(&intersection_ex(&ps, &pc, safety));
        o.paths(&diff_clipped(&ps, &pc, safety));
        o.paths(&intersection_clipped(&ps, &pc, safety));
    }
}

fn open_paths(i: &mut In, o: &mut Out) {
    let (s, ec) = (i.polylines(), i.exs());
    let pc = ex_polygon::to_polygons(&ec);
    o.paths(&diff_pl(&s, &pc));
    o.paths(&diff_pl(&s, &ec));
    o.paths(&intersection_pl(&s, &pc));
    o.paths(&intersection_pl(&s, &ec));
    if let (Some(s0), Some(ec0)) = (s.first(), ec.first()) {
        o.paths(&diff_pl(s0, ec0));
        o.paths(&intersection_pl(s0, ec0));
        o.b(ec0.contains_polyline(s0));
        o.b(ec0.contains_polylines(&s));
    }
    let lines: Lines = s.iter().flat_map(Polyline::lines).collect();
    o.lines(&diff_ln(&lines, &pc));
    o.lines(&intersection_ln(&lines, &pc));
}

fn polygon_op(i: &mut In, o: &mut Out) {
    let (tolerance, angle, q, index) = (i.d(), i.d(), i.p(), i.i() as usize);
    let p = Polygon::from(i.path());
    let line = Polyline::from(p.points.clone());
    o.d(p.area());
    o.b(p.is_counter_clockwise());
    o.d(p.length());
    o.lines(&p.lines());
    o.bbox(&p.bounding_box());
    o.bbox(&p.bounding_box().inflated(tolerance));
    o.p(p.bounding_box().center());
    o.p(p.centroid());
    o.path(&p.split_at_index(index).points);
    o.p(p.point_projection(q));
    o.b(p.contains(q, true));
    o.b(p.contains(q, false));
    o.b(multi_point::has_duplicate_points(p.points.clone()));
    o.path(&multi_point::douglas_peucker(&p.points, tolerance));
    o.d(line.length());
    o.paths(&p.simplify(tolerance));
    let mut c = p.clone();
    c.douglas_peucker(tolerance);
    o.path(&c.points);
    let mut edited = |edit: &dyn Fn(&mut Polygon) -> bool, reports: bool| {
        let mut c = p.clone();
        let changed = edit(&mut c);
        if reports {
            o.b(changed);
        }
        o.path(&c.points);
    };
    edited(
        &|c| multi_point::remove_duplicate_points(&mut c.points),
        true,
    );
    edited(
        &|c| multi_point::remove_colinear_points(&mut c.points),
        true,
    );
    edited(&polygon::remove_same_neighbor, true);
    edited(&polygon::remove_sticks, true);
    for step in 0..3 {
        let edit = |c: &mut Polygon| {
            match step {
                0 => polygon::remove_collinear(c),
                1 => multi_point::rotate(&mut c.points, angle),
                _ => multi_point::rotate_around(&mut c.points, angle, q),
            }
            true
        };
        edited(&edit, false);
    }
    let polyline = |edit: &dyn Fn(&mut Polyline)| {
        let mut l = line.clone();
        edit(&mut l);
        l.points
    };
    o.path(&polyline(&|l| l.clip_end(tolerance * 10.0)));
    o.path(&polyline(&|l| l.clip_start(tolerance * 10.0)));
    o.path(&polyline(&|l| l.extend_end(tolerance)));
    o.path(&polyline(&|l| l.extend_start(tolerance)));
    o.i(q.nearest_point_index(&p.points).map_or(-1, |n| n as i64));
}

fn polygon_lists(i: &mut In, o: &mut Out) {
    let (tolerance, min_area, q, e) = (i.d(), i.d(), i.p(), i.exs());
    let ps = ex_polygon::to_polygons(&e);
    o.d(polygon::area(&ps));
    o.bbox(&polygon::get_extents(&ps));
    o.b(polygon::contains(&ps, q, true));
    o.b(polygon::contains(&ps, q, false));
    o.b(polygon::has_duplicate_points(&ps));
    o.paths(&polygons_simplify(&ps, tolerance));
    let mut edited = |edit: &dyn Fn(&mut Polygons) -> bool| {
        let mut c = ps.clone();
        let changed = edit(&mut c);
        o.b(changed);
        o.paths(&c);
    };
    edited(&polygon::remove_same_neighbor_all);
    edited(&polygon::remove_sticks_all);
    edited(&polygon::remove_degenerate);
    edited(&|c| polygon::remove_small(c, min_area));
    let mut c = ps.clone();
    c.iter_mut().for_each(|p| {
        p.make_clockwise();
    });
    for p in &c {
        ps.iter().for_each(|r| o.b(polygon::polygons_match(p, r)));
    }
    o.d(ex_polygon::area(&e));
    o.bbox(&ex_polygon::get_extents(&e));
    o.b(ex_polygon::has_duplicate_points(&e));
    o.exs(&expolygons_simplify(&e, tolerance));
    o.b(ex_polygon::expolygons_contain(&e, q, true));
    for x in &e {
        o.paths(&x.simplify_p(tolerance));
        o.b(x.contains(q, true));
        o.b(x.contains(q, false));
        o.p(x.point_projection(q));
        e.iter().for_each(|y| o.b(x.overlaps(y)));
    }
    let mut t = e.clone();
    o.b(ex_polygon::remove_same_neighbor_ex(&mut t));
    o.exs(&t);
    t = e.clone();
    t.iter_mut()
        .for_each(|x| o.b(ex_polygon::remove_sticks_ex(x)));
    o.exs(&t);
    t = e.clone();
    o.b(ex_polygon::remove_small_and_small_holes(&mut t, min_area));
    o.exs(&t);
    t = e.clone();
    t.iter_mut().for_each(|x| x.douglas_peucker(tolerance));
    o.exs(&t);
    if e.iter().any(|x| x.contour.area() > 0.0) {
        t = e.clone();
        ex_polygon::keep_largest_contour_only(&mut t);
        o.exs(&t);
    }
}

/// The polygon operations that a layer goes through, see `layer_chain` in `harness.cpp`.
fn layer_chain(i: &mut In, o: &mut Out) {
    use ApplySafetyOffset::{No, Yes};
    use JoinType::Square;
    use ex_polygon::to_polygons;
    let subject_bbox =
        |ps: &[ExPolygon], b: &BoundingBox| clip_clipper_polygons_with_subject_bbox(ps, b, false);

    const EXT_PERIMETER_WIDTH: i32 = 41999;
    const EXT_PERIMETER_SPACING: i32 = 37707;
    const EXT_PERIMETER_SPACING2: i32 = 39207;
    const PERIMETER_WIDTH: i32 = 44999;
    const PERIMETER_SPACING: i32 = 40707;
    const SOLID_INFILL_SPACING: i32 = 37707;
    const EXT_SMALLER_WIDTH: i32 = 37851;
    const TOLERANCE: f64 = 0.4;
    let min_spacing = (f64::from(PERIMETER_SPACING) * (1.0 - TOLERANCE)) as i32;
    let ext_min_spacing_smaller = (f64::from(EXT_PERIMETER_SPACING) * (1.0 - 0.22)) as i32;
    let min_infill_spacing = (f64::from(SOLID_INFILL_SPACING) * (1.0 - TOLERANCE)) as i32;
    let half = |v: i32| f64::from(v) / 2.0;
    let resolution = 1200.0;

    let [slice, upper, lower] = [(); 3].map(|()| {
        let unioned = o.log_exs(union_ex_fill(&i.polygons(), PolyFillType::NonZero));
        let closing_radius = (f64::from(0.049f32) / SCALING_FACTOR) as f32;
        o.log_exs(offset2_ex(&unioned, closing_radius, -closing_radius))
    });

    for e in &slice {
        let deltas = |c: &Polygon| {
            (0..c.points.len())
                .map(|n| -3750.0 * (n * 7 % 5) as f32)
                .collect()
        };
        let deltas: Vec<Vec<f32>> = e.contours().map(deltas).collect();
        o.exs(&variable_offset_inner_ex(e, &deltas, 2.0));
    }

    let lower_series = [-16899.0, 20000.0].map(|delta| o.log_paths(offset(&lower, delta)));

    let (mut fill_expolygons, mut fill_no_overlap) = (ExPolygons::new(), ExPolygons::new());
    let mut walls = Polygons::new();
    for surface in &slice {
        let mut last = o.log_exs(union_ex(&surface.simplify_p(0.2 * resolution)));
        let (mut gaps, mut offsets) = (ExPolygons::new(), ExPolygons::new());
        for expolygon in &last {
            let offset_result = o.log_exs(offset2_ex(
                std::slice::from_ref(expolygon),
                -((half(EXT_PERIMETER_WIDTH) + half(ext_min_spacing_smaller)) as f32),
                half(ext_min_spacing_smaller) as f32,
            ));
            let narrow = offset_result.is_empty()
                && expolygon.area()
                    < f64::from(EXT_PERIMETER_WIDTH + ext_min_spacing_smaller) * 1e6;
            let width = if narrow {
                EXT_SMALLER_WIDTH
            } else {
                EXT_PERIMETER_WIDTH
            };
            offsets.extend(o.log_exs(offset_ex(expolygon, -(half(width) as f32))));
        }
        walls.extend(to_polygons(&offsets));
        last = offsets;
        if last.is_empty() {
            continue;
        }

        let offset_top_surface = 80177;
        let min_width_top_surface = 2.0
            * f64::max(
                f64::from(EXT_PERIMETER_SPACING) / 2.0,
                half(PERIMETER_WIDTH),
            );
        let last_box = ex_polygon::get_extents(&last).inflated(SCALED_EPSILON);
        o.bbox(&last_box);
        let upper_clipped = o.log_paths(subject_bbox(&upper, &last_box));
        let upper_clipped = o.log_paths(offset(&upper_clipped, min_width_top_surface as f32));
        let fill_clip = o.log_exs(offset_ex(&last, -EXT_PERIMETER_SPACING as f32));
        let top_polygons = o.log_exs(diff_ex(&last, &upper_clipped, Yes));
        let temp_gap = o.log_exs(diff_ex(&top_polygons, &fill_clip, No));
        let growth = f64::from(offset_top_surface) + min_width_top_surface
            - f64::from(EXT_PERIMETER_SPACING / 2);
        let mut inner_polygons = o.log_exs(diff_ex(
            &last,
            &offset_ex(&top_polygons, growth as f32),
            Yes,
        ));
        let lower_clipped = o.log_paths(subject_bbox(&lower, &last_box));
        let bridge_checker = o.log_exs(offset_ex(
            &diff_ex(&last, &lower_clipped, Yes),
            (1.5 * f64::from(PERIMETER_WIDTH)) as f32,
        ));
        if !bridge_checker.is_empty()
            && !intersection_ex(&bridge_checker, &inner_polygons, No).is_empty()
        {
            inner_polygons = o.log_exs(union_ex_both(&inner_polygons, &bridge_checker));
        }
        let top_polygons = o.log_exs(diff_ex(&fill_clip, &inner_polygons, Yes));
        let top_fills = o.log_exs(union_ex_both(&[], &top_polygons));
        let fill_clip = o.log_exs(offset_ex(&last, (EXT_PERIMETER_SPACING / 2 - 22500) as f32));
        last = o.log_exs(intersection_ex(&inner_polygons, &last, No));
        last = o.log_exs(union_ex_both(&last, &temp_gap));

        for distance in [EXT_PERIMETER_SPACING2, PERIMETER_SPACING] {
            let offsets = o.log_exs(offset2_ex(
                &last,
                -((f64::from(distance) + half(min_spacing) - 1.0) as f32),
                (half(min_spacing) - 1.0) as f32,
            ));
            gaps.extend(o.log_exs(diff_ex(
                &offset(&last, -((0.5 * f64::from(distance)) as f32)),
                &offset(&offsets, (0.5 * f64::from(distance) + 10.0) as f32),
                No,
            )));
            if distance == EXT_PERIMETER_SPACING2 {
                walls.extend(to_polygons(&offsets));
                last = offsets;
            }
        }
        if !gaps.is_empty() {
            let min = 0.2 * f64::from(PERIMETER_WIDTH) * (1.0 - TOLERANCE);
            let max = 2.0 * f64::from(PERIMETER_SPACING);
            let gaps_ex = o.log_exs(diff_ex(
                &opening_ex(&gaps, (min / 2.0) as f32),
                &offset2_ex(&gaps, -((max / 2.0) as f32), (max / 2.0 + 10.0) as f32),
                No,
            ));
            let mut covered = Polygons::new();
            for mut ex in gaps_ex {
                ex.douglas_peucker(0.2 * resolution);
                for pl in ex_polygon::to_polylines(&[ex]) {
                    covered.extend(offset_polylines(&pl, 10010.0));
                }
            }
            o.paths(&covered);
            last = o.log_exs(diff_ex(&last, &covered, No));
        }
        let infill_peri_overlap = 5880;
        let inset = PERIMETER_SPACING / 2 - infill_peri_overlap;
        let pp: Polygons = last
            .iter()
            .flat_map(|ex| ex.simplify_p(resolution))
            .collect();
        let not_filled_exp = o.log_exs(union_ex(&pp));
        let shrinking = (f64::from(-inset) - half(min_infill_spacing)) as f32;
        let mut infill_exp = o.log_exs(offset2_ex(
            &not_filled_exp,
            shrinking,
            half(min_infill_spacing) as f32,
        ));
        let top_infill_exp = o.log_exs(intersection_ex(
            &fill_clip,
            &offset_ex(&top_fills, (EXT_PERIMETER_SPACING / 2) as f32),
            No,
        ));
        if !top_fills.is_empty() {
            let grown = offset_ex(&top_infill_exp, infill_peri_overlap as f32);
            infill_exp = o.log_exs(union_ex_both(&infill_exp, &grown));
        }
        fill_expolygons.extend(infill_exp);
        let growth = (min_infill_spacing / 2 - infill_peri_overlap) as f32;
        let mut without_overlap = o.log_exs(offset2_ex(&not_filled_exp, shrinking, growth));
        if !top_fills.is_empty() {
            without_overlap = o.log_exs(union_ex_both(&without_overlap, &top_infill_exp));
        }
        fill_no_overlap.extend(without_overlap);
    }

    if !walls.is_empty() {
        let walls_box = polygon::get_extents(&walls).inflated(SCALED_EPSILON);
        for series in &lower_series {
            let clip = o.log_paths(clip_clipper_polygons_with_subject_bbox(
                series, &walls_box, false,
            ));
            o.paths(&intersection_pl(&polygon::to_polylines(&walls), &clip));
            o.paths(&diff_pl(&polygon::to_polylines(&walls), &clip));
        }
        o.paths(&union_pt_chained_outside_in(&walls));
    }

    let width_10 = EXT_PERIMETER_WIDTH as f32 / 10.0;
    let mut top = o.log_exs(opening_ex(&diff_ex(&slice, &upper, Yes), width_10));
    let bottom = o.log_exs(opening_ex(&diff_ex(&slice, &lower, Yes), width_10));
    if !top.is_empty() && !bottom.is_empty() {
        top = o.log_exs(diff_ex(&to_polygons(&top), &bottom, No));
    }
    let top_bottom: ExPolygons = top.iter().chain(&bottom).cloned().collect();
    let internal = o.log_exs(diff_ex(&slice, &top_bottom, No));

    let fill_top = o.log_exs(intersection_ex(&top, &fill_expolygons, No));
    let fill_bottom = o.log_exs(intersection_ex(&bottom, &fill_expolygons, No));
    let fill_internal = o.log_exs(intersection_ex(&internal, &fill_expolygons, No));

    let expansion = 0.5 * SOLID_INFILL_SPACING as f32;
    let mut shell = o.log_paths(offset(&diff_ex(&lower, &slice, Yes), expansion));
    shell.extend(o.log_paths(offset(&diff_ex(&upper, &slice, Yes), expansion)));
    shell = o.log_paths(union_(&shell));
    let holes = o.log_paths(intersection(&to_polygons(&upper), &to_polygons(&lower), No));
    let polygons_internal = to_polygons(&fill_internal);
    shell = o.log_paths(intersection(&shell, &polygons_internal, Yes));
    shell.extend(o.log_paths(diff(&polygons_internal, &holes, No)));
    let min_infill = min_infill_spacing as f32;
    let narrow_shell = 0.5 * 0.65 * min_infill;
    let narrow_sparse = 0.5 * 1.2 * min_infill;
    let tiny_overlap = 0.2 * min_infill;
    let closed = offset2_ex_with(
        &union_ex(&shell),
        -narrow_shell,
        narrow_shell + narrow_sparse,
        Square,
        DEFAULT_MITER_LIMIT,
    );
    let shrinking = tiny_overlap - narrow_sparse;
    let mut regularized = o.log_exs(offset_ex_with(
        &closed,
        shrinking,
        Square,
        DEFAULT_MITER_LIMIT,
    ));
    let epsilon = SCALED_EPSILON as f32;
    let internal_volume = o.log_paths(closing(&polygons_internal, epsilon, epsilon));
    regularized.retain(|p| {
        let ps = to_polygons(std::slice::from_ref(p));
        let visible = !o.log_paths(diff(&ps, &holes, No)).is_empty();
        let left = o
            .log_paths(diff(&internal_volume, &expand(&ps, min_infill), No))
            .len();
        let small = p.area() < f64::from(min_infill_spacing) * 1.5e5
            || (p.area() < f64::from(min_infill_spacing) * 8e5 && !visible);
        !(small && left >= internal_volume.len())
    });
    let solid = o.log_exs(intersection_ex(&polygons_internal, &regularized, No));
    let fill_internal = o.log_exs(diff_ex(&fill_internal, &regularized, No));

    let closing_radius = 0.55 * 0.65 * 1.05 * SOLID_INFILL_SPACING as f32;
    let grown = offset_ex_with(
        &to_polygons(&fill_top),
        10000.0,
        Square,
        DEFAULT_MITER_LIMIT,
    );
    let mut expanded = fill_top;
    expanded.extend(o.log_exs(intersection_ex(&grown, &union_ex(&solid), No)));
    let fill_top = o.log_exs(closing_ex_expolygons(&expanded, closing_radius));
    let solid = o.log_exs(diff_ex(&solid, &fill_top, No));

    let spacing = SOLID_INFILL_SPACING as f32;
    let unsupported = o.log_paths(closing(&to_polygons(&fill_internal), epsilon, epsilon));
    let solids = o.log_paths(shrink(&to_polygons(&solid), spacing));
    let solids = o.log_paths(expand(&solids, 4.0 * spacing));
    let unsupported = o.log_paths(shrink(&unsupported, 3.0 * spacing));
    let unsupported = o.log_paths(diff(&unsupported, &solids, No));
    let bridging = o.log_paths(opening(&unsupported, spacing, spacing));
    o.paths(&closing(&bridging, spacing, spacing));

    let (mut fills, mut all_polygons) = (ExPolygons::new(), Polygons::new());
    for fill in [&fill_bottom, &fill_top, &solid, &fill_internal] {
        let ps = to_polygons(fill);
        fills.extend(o.log_exs(if all_polygons.is_empty() {
            union_safety_offset_ex(&ps)
        } else {
            diff_ex(&ps, &all_polygons, Yes)
        }));
        all_polygons.extend(ps);
    }
    o.exs(&intersection_ex(&fills, &fill_no_overlap, No));
    let half_spacing = (SOLID_INFILL_SPACING / 2) as f32;
    let opened = opening(
        &all_polygons,
        half_spacing,
        half_spacing + CLIPPER_SAFETY_OFFSET,
    );
    o.paths(&diff(&all_polygons, &opened, No));

    for fill in &fills {
        for angle in [0.0f32, -std::f32::consts::FRAC_PI_4, 1.1] {
            let (aoffset1, aoffset2) = (-2074, -18853);
            let mut polygons_src = fill.clone();
            if angle != 0.0 {
                multi_point::rotate(&mut polygons_src.contour.points, angle.into());
                for hole in &mut polygons_src.holes {
                    multi_point::rotate(&mut hole.points, angle.into());
                }
            }
            ex_polygon::remove_sticks_ex(&mut polygons_src);
            let miter = JoinType::Miter;
            let mut outer = o.log_paths(offset_with(&polygons_src, aoffset1 as f32, miter, 3.0));
            let shrinking = -((aoffset1 - aoffset2) as f32);
            let mut inner = o.log_paths(offset_with(&outer, shrinking, miter, 3.0));
            let min_area_threshold = 0.01 * f64::from(aoffset2) * f64::from(aoffset2);
            for ps in [&mut outer, &mut inner] {
                polygon::remove_small(ps, min_area_threshold);
                polygon::remove_sticks_all(ps);
                for p in ps.iter_mut() {
                    multi_point::remove_duplicate_points(&mut p.points);
                }
                o.paths(ps);
            }
            if outer.is_empty() {
                continue;
            }
            let b = polygon::get_extents(&outer);
            let lines: Polylines = (b.min.x + 1000..b.max.x)
                .step_by(300_000)
                .map(|x| {
                    let (y1, y2) = (b.min.y - 1000, b.max.y + 1000);
                    vec![Point { x, y: y1 }, Point { x: x + 5000, y: y2 }].into()
                })
                .collect();
            o.paths(&intersection_pl(&lines, &inner));
            o.paths(&diff_pl(&lines, &outer));
        }
    }
}
