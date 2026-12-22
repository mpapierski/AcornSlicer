// SPDX-License-Identifier: AGPL-3.0-only
// Runs a stream of operations through Bambu Studio's own code (v02.09.02.62). Reads cases
// from stdin and writes results to stdout; oracle/ops.rs is the same dispatcher in Rust.
//
// Both streams hold little-endian 32-bit words. A case is its number of words, then the
// operation and its arguments. A result is its number of words, then the output. A double
// takes two words, a float one, a list starts with its length.
#include "ClipperUtils.hpp"
#include "ClipperZUtils.hpp"
#include "Geometry.hpp"
#include "Line.hpp"
#include "ShortestPath.hpp"

#include <csetjmp>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <sys/time.h>

using namespace Slic3r;
namespace CL = Slic3r::ClipperLib;
namespace CZ = ClipperLib_Z;

// Instantiated in the extract of ShortestPath.cpp that build.sh compiles.
std::vector<std::pair<size_t, bool>> oracle_chain_segments(
    const Points &ends, const std::vector<int> &could_reverse, const Point *start_near);

struct In
{
    std::vector<int32_t> w;
    size_t               pos = 0;

    int32_t i() { return w.at(pos++); }
    bool    b() { return i() != 0; }
    float   f() { int32_t v = i(); float out; memcpy(&out, &v, 4); return out; }
    double  d() { double out; memcpy(&out, w.data() + pos, 8); pos += 2; return out; }
    template<class E> E e() { return E(i()); }
    Point   p() { int32_t x = i(), y = i(); return Point(x, y); }
    Points  path() { Points out(i()); for (Point &q : out) q = p(); return out; }
    VecOfPoints paths() { VecOfPoints out(i()); for (Points &q : out) q = path(); return out; }
    Polygons  polygons() { return to_polygons(paths()); }
    Polylines polylines() { Polylines out; for (Points &q : paths()) out.emplace_back(std::move(q)); return out; }
    ExPolygon ex()
    {
        Polygons  ps = polygons();
        ExPolygon out(ps.front());
        out.holes.assign(ps.begin() + 1, ps.end());
        return out;
    }
    ExPolygons exs() { ExPolygons out(i()); for (ExPolygon &q : out) q = ex(); return out; }
    CZ::Path zpath() { CZ::Path out(i()); for (auto &q : out) { q.x() = i(); q.y() = i(); q.z() = i(); } return out; }
    CZ::Paths zpaths() { CZ::Paths out(i()); for (auto &q : out) q = zpath(); return out; }
};

struct Out
{
    std::vector<int32_t> w;

    void i(int64_t v) { w.push_back(int32_t(v)); }
    void d(double v) { int32_t b[2]; memcpy(b, &v, 8); w.push_back(b[0]); w.push_back(b[1]); }
    void p(const Point &q) { i(q.x()); i(q.y()); }
    void path(const Points &ps) { i(ps.size()); for (const Point &q : ps) p(q); }
    void paths(const VecOfPoints &ps) { i(ps.size()); for (const Points &q : ps) path(q); }
    void polygons(const Polygons &ps) { i(ps.size()); for (const Polygon &q : ps) path(q.points); }
    void polylines(const Polylines &ps) { i(ps.size()); for (const Polyline &q : ps) path(q.points); }
    void lines(const Lines &ls) { i(ls.size()); for (const Line &l : ls) { p(l.a); p(l.b); } }
    void ex(const ExPolygon &e) { i(e.holes.size() + 1); path(e.contour.points); for (const Polygon &h : e.holes) path(h.points); }
    void exs(const ExPolygons &es) { i(es.size()); for (const ExPolygon &e : es) ex(e); }
    void bbox(const BoundingBox &b) { p(b.min); p(b.max); i(b.defined); }
    void node(const CL::PolyNode &n)
    {
        i(n.IsOpen());
        i(n.IsHole());
        path(n.Contour);
        childs(n);
    }
    void childs(const CL::PolyNode &n) { i(n.ChildCount()); for (auto *c : n.Childs) node(*c); }
    void tree(const CL::PolyTree &t) { i(t.Total()); childs(t); }
    void zpath(const CZ::Path &ps) { i(ps.size()); for (const auto &q : ps) { i(q.x()); i(q.y()); i(q.z()); } }
    void znode(const CZ::PolyNode &n) { i(n.IsOpen()); zpath(n.Contour); zchilds(n); }
    void zchilds(const CZ::PolyNode &n) { i(n.ChildCount()); for (auto *c : n.Childs) znode(*c); }
};

static constexpr int LayerChain = 60;

// Kinds of a polygon argument.
enum { KPolygon, KPolygons, KExPolygon, KExPolygons };

// The polygon operations that a layer goes through with the configuration of the fixtures
// (0.4 mm nozzle, 0.2 mm layers, 2 walls), in Studio's order. Loops of the layer, of the
// one above and of the one below come from a mesh, every intermediate result is output.
// oracle/ops.rs repeats this function line by line.
static void layer_chain(In &in, Out &out)
{
    using ClipperUtils::clip_clipper_polygons_with_subject_bbox;
    const auto Yes = ApplySafetyOffset::Yes;
    auto exs = [&out](ExPolygons e) { out.exs(e); return e; };
    auto polys = [&out](Polygons p) { out.polygons(p); return p; };

    // Flows of Flow.cpp for widths 0.42 (external perimeter, solid infill) and 0.45.
    const coord_t ext_perimeter_width = 41999, ext_perimeter_spacing = 37707, ext_perimeter_spacing2 = 39207;
    const coord_t perimeter_width = 44999, perimeter_spacing = 40707, solid_infill_spacing = 37707;
    const coord_t min_spacing             = coord_t(perimeter_spacing * (1 - INSET_OVERLAP_TOLERANCE));
    const coord_t ext_min_spacing_smaller = coord_t(ext_perimeter_spacing * (1 - 0.22));
    const coord_t ext_smaller_width       = 37851;
    const coord_t min_perimeter_infill_spacing = coord_t(solid_infill_spacing * (1. - INSET_OVERLAP_TOLERANCE));
    const double  resolution = 1200;

    // TriangleMeshSlicer.cpp, make_expolygons
    ExPolygons slices[3];
    for (ExPolygons &s : slices) {
        ExPolygons unioned = exs(union_ex(in.polygons(), CL::pftNonZero));
        s = exs(offset2_ex(unioned, scale_(0.049f), - scale_(0.049f)));
    }
    const ExPolygons &slice = slices[0], &upper = slices[1], &lower = slices[2];

    // ElephantFootCompensation.cpp, with made up distances
    for (const ExPolygon &e : slice) {
        std::vector<std::vector<float>> deltas(e.num_contours());
        for (size_t k = 0; k < deltas.size(); ++k)
            for (size_t n = 0; n < e.contour_or_hole(k).size(); ++n)
                deltas[k].push_back(-3750.f * float(n * 7 % 5));
        exs(variable_offset_inner_ex(e, deltas, 2.));
    }

    // PerimeterGenerator.cpp, generate_lower_polygons_series
    const Polygons lower_series[2] = {polys(offset(lower, -16899.f)), polys(offset(lower, 20000.f))};

    // PerimeterGenerator.cpp, process_classic
    ExPolygons fill_expolygons, fill_no_overlap;
    Polygons   walls;
    for (const ExPolygon &surface : slice) {
        ExPolygons last = exs(union_ex(surface.simplify_p(0.2 * resolution)));
        ExPolygons gaps, top_fills, fill_clip, offsets;
        for (const ExPolygon &expolygon : last) {
            ExPolygons offset_result = exs(offset2_ex(ExPolygons{expolygon},
                -float(ext_perimeter_width / 2. + ext_min_spacing_smaller / 2.),
                +float(ext_min_spacing_smaller / 2.)));
            bool narrow = offset_result.empty() &&
                expolygon.area() < double(ext_perimeter_width + ext_min_spacing_smaller) * scale_(10);
            append(offsets, exs(offset_ex(expolygon, -float((narrow ? ext_smaller_width : ext_perimeter_width) / 2.))));
        }
        append(walls, to_polygons(offsets));
        last = std::move(offsets);
        if (last.empty())
            continue;

        // Split off the top surface.
        {
            const coord_t offset_top_surface = 80177;
            const double  min_width_top_surface = 2. * std::max(ext_perimeter_spacing / 2.0, perimeter_width / 2.0);
            BoundingBox   last_box = get_extents(last);
            last_box.offset(SCALED_EPSILON);
            out.bbox(last_box);
            Polygons upper_clipped = polys(clip_clipper_polygons_with_subject_bbox(upper, last_box));
            upper_clipped = polys(offset(upper_clipped, min_width_top_surface));
            fill_clip = exs(offset_ex(last, -double(ext_perimeter_spacing)));
            ExPolygons top_polygons   = exs(diff_ex(last, upper_clipped, Yes));
            ExPolygons temp_gap       = exs(diff_ex(top_polygons, fill_clip));
            ExPolygons inner_polygons = exs(diff_ex(last,
                offset_ex(top_polygons, offset_top_surface + min_width_top_surface - double(ext_perimeter_spacing / 2)), Yes));
            Polygons   lower_clipped  = polys(clip_clipper_polygons_with_subject_bbox(lower, last_box));
            ExPolygons bridge_checker = exs(offset_ex(diff_ex(last, lower_clipped, Yes), 1.5 * double(perimeter_width)));
            if (! bridge_checker.empty() && ! intersection_ex(bridge_checker, inner_polygons).empty())
                inner_polygons = exs(union_ex(inner_polygons, bridge_checker));
            top_polygons = exs(diff_ex(fill_clip, inner_polygons, Yes));
            top_fills    = exs(union_ex(top_fills, top_polygons));
            fill_clip    = exs(offset_ex(last, double(ext_perimeter_spacing / 2) - 22500.));
            last         = exs(intersection_ex(inner_polygons, last));
            last         = exs(union_ex(last, temp_gap));
        }

        // The second wall and the gaps on both sides of it.
        for (int i = 1; i < 3; ++i) {
            coord_t distance = (i == 1) ? ext_perimeter_spacing2 : perimeter_spacing;
            offsets = exs(offset2_ex(last, -float(distance + min_spacing / 2. - 1.), float(min_spacing / 2. - 1.)));
            append(gaps, exs(diff_ex(
                offset(last, -float(0.5 * distance)),
                offset(offsets, float(0.5 * distance + 10)))));
            if (i == 1) {
                append(walls, to_polygons(offsets));
                last = std::move(offsets);
            }
        }
        if (! gaps.empty()) {
            double     min = 0.2 * perimeter_width * (1 - INSET_OVERLAP_TOLERANCE);
            double     max = 2. * perimeter_spacing;
            ExPolygons gaps_ex = exs(diff_ex(
                opening_ex(gaps, float(min / 2.)),
                offset2_ex(gaps, -float(max / 2.), float(max / 2. + ClipperSafetyOffset))));
            // ExtrusionEntity.cpp, polygons_covered_by_width. The medial axis is not part of
            // this port, the outlines of the gaps take its place.
            Polygons covered;
            for (ExPolygon &ex : gaps_ex) {
                ex.douglas_peucker(0.2 * resolution);
                for (const Polyline &pl : to_polylines(ex))
                    append(covered, offset(pl, 10010.f));
            }
            polys(covered);
            last = exs(diff_ex(last, covered));
        }
        const coord_t infill_peri_overlap = 5880;
        const coord_t inset               = perimeter_spacing / 2 - infill_peri_overlap;
        Polygons pp;
        for (ExPolygon &ex : last)
            ex.simplify_p(resolution, &pp);
        ExPolygons not_filled_exp = exs(union_ex(pp));
        ExPolygons infill_exp     = exs(offset2_ex(not_filled_exp,
            float(-inset - min_perimeter_infill_spacing / 2.), float(min_perimeter_infill_spacing / 2.)));
        ExPolygons top_infill_exp = exs(intersection_ex(fill_clip, offset_ex(top_fills, double(ext_perimeter_spacing / 2))));
        if (! top_fills.empty())
            infill_exp = exs(union_ex(infill_exp, offset_ex(top_infill_exp, double(infill_peri_overlap))));
        append(fill_expolygons, infill_exp);
        ExPolygons without_overlap = exs(offset2_ex(not_filled_exp,
            float(-inset - min_perimeter_infill_spacing / 2.), float(min_perimeter_infill_spacing / 2 - infill_peri_overlap)));
        if (! top_fills.empty())
            without_overlap = exs(union_ex(without_overlap, top_infill_exp));
        append(fill_no_overlap, without_overlap);
    }

    // Overhang detection clips the walls, GCode.cpp orders them.
    if (! walls.empty()) {
        BoundingBox walls_box = get_extents(walls);
        walls_box.offset(SCALED_EPSILON);
        for (const Polygons &series : lower_series) {
            Polygons clip = polys(clip_clipper_polygons_with_subject_bbox(series, walls_box));
            out.polylines(intersection_pl(to_polylines(walls), clip));
            out.polylines(diff_pl(to_polylines(walls), clip));
        }
        polys(union_pt_chained_outside_in(walls));
    }

    // PrintObject.cpp, detect_surfaces_type
    const float width_10 = float(ext_perimeter_width) / 10.f;
    ExPolygons  top      = exs(opening_ex(diff_ex(slice, upper, Yes), width_10));
    ExPolygons  bottom   = exs(opening_ex(diff_ex(slice, lower, Yes), width_10));
    if (! top.empty() && ! bottom.empty())
        top = exs(diff_ex(to_polygons(top), bottom));
    ExPolygons top_bottom = top;
    append(top_bottom, bottom);
    ExPolygons internal = exs(diff_ex(slice, top_bottom));

    // LayerRegion.cpp, slices_to_fill_surfaces_clipped
    ExPolygons fill_top      = exs(intersection_ex(top, fill_expolygons));
    ExPolygons fill_bottom   = exs(intersection_ex(bottom, fill_expolygons));
    ExPolygons fill_internal = exs(intersection_ex(internal, fill_expolygons));

    // PrintObject.cpp, discover_vertical_shells
    ExPolygons solid;
    {
        const float expansion = 0.5f * float(solid_infill_spacing);
        Polygons    shell     = polys(offset(diff_ex(lower, slice, Yes), expansion));
        append(shell, polys(offset(diff_ex(upper, slice, Yes), expansion)));
        shell = polys(union_(shell));
        const Polygons holes = polys(intersection(to_polygons(upper), to_polygons(lower)));
        const Polygons polygons_internal = to_polygons(fill_internal);
        shell = polys(intersection(shell, polygons_internal, Yes));
        append(shell, polys(diff(polygons_internal, holes)));
        const float narrow_shell  = 0.5f * 0.65f * float(min_perimeter_infill_spacing);
        const float narrow_sparse = 0.5f * 1.2f * float(min_perimeter_infill_spacing);
        const float tiny_overlap  = 0.2f * float(min_perimeter_infill_spacing);
        ExPolygons  regularized = exs(shrink_ex(
            offset2_ex(union_ex(shell), -narrow_shell, narrow_shell + narrow_sparse, CL::jtSquare),
            narrow_sparse - tiny_overlap, CL::jtSquare));
        const Polygons internal_volume = polys(closing(polygons_internal, float(SCALED_EPSILON)));
        ExPolygons kept;
        for (const ExPolygon &p : regularized) {
            bool   visible = ! polys(diff(to_polygons(p), holes)).empty();
            size_t left    = polys(diff(internal_volume, expand(to_polygons(p), min_perimeter_infill_spacing))).size();
            bool   small   = p.area() < min_perimeter_infill_spacing * 1.5e5 ||
                (p.area() < min_perimeter_infill_spacing * 8e5 && ! visible);
            if (! (small && left >= internal_volume.size()))
                kept.push_back(p);
        }
        solid         = exs(intersection_ex(polygons_internal, kept));
        fill_internal = exs(diff_ex(fill_internal, kept));
    }

    // LayerRegion.cpp, expand_merge_surfaces. One expansion stands for the waves of
    // RegionExpansion.cpp, which use Clipper 2.
    {
        const float closing_radius = 0.55f * 0.65f * 1.05f * float(solid_infill_spacing);
        ExPolygons  expanded = fill_top;
        append(expanded, exs(intersection_ex(expand_ex(to_polygons(fill_top), 10000.f, CL::jtSquare), union_ex(solid))));
        fill_top = exs(closing_ex(expanded, closing_radius));
        solid    = exs(diff_ex(solid, fill_top));
    }

    // PrintObject.cpp, bridge_over_infill
    {
        const float spacing     = float(solid_infill_spacing);
        Polygons    unsupported = polys(closing(to_polygons(fill_internal), float(SCALED_EPSILON)));
        Polygons    solids      = polys(shrink(to_polygons(solid), 1 * spacing));
        solids                  = polys(expand(solids, (1 + 3) * spacing));
        unsupported             = polys(shrink(unsupported, 3 * spacing));
        unsupported             = polys(diff(unsupported, solids));
        Polygons bridging       = polys(opening(unsupported, spacing));
        polys(closing(bridging, spacing));
    }

    // Fill.cpp, group_fills
    ExPolygons fills;
    {
        Polygons all_polygons;
        for (const ExPolygons *fill : {&fill_bottom, &fill_top, &solid, &fill_internal}) {
            Polygons ps = to_polygons(*fill);
            append(fills, exs(all_polygons.empty() ? union_safety_offset_ex(ps) : diff_ex(ps, all_polygons, Yes)));
            append(all_polygons, ps);
        }
        exs(intersection_ex(fills, fill_no_overlap));
        polys(diff(all_polygons, opening(all_polygons, float(solid_infill_spacing / 2), float(solid_infill_spacing / 2 + ClipperSafetyOffset))));
    }

    // FillRectilinear.cpp, ExPolygonWithOffset for several directions of infill
    for (const ExPolygon &fill : fills)
        for (float angle : {0.f, -0.7853982f, 1.1f}) {
            const coord_t aoffset1 = -2074, aoffset2 = -18853;
            ExPolygon     polygons_src = fill;
            if (angle != 0.f) {
                polygons_src.contour.rotate(angle);
                for (Polygon &hole : polygons_src.holes)
                    hole.rotate(angle);
            }
            remove_sticks(polygons_src);
            Polygons polygons_outer = polys(offset(polygons_src, float(aoffset1), CL::jtMiter, 3.));
            Polygons polygons_inner = polys(shrink(polygons_outer, float(aoffset1 - aoffset2), CL::jtMiter, 3.));
            const double min_area_threshold = 0.01 * aoffset2 * aoffset2;
            for (Polygons *ps : {&polygons_outer, &polygons_inner}) {
                remove_small(*ps, min_area_threshold);
                remove_sticks(*ps);
                for (Polygon &p : *ps)
                    p.remove_duplicate_points();
                polys(*ps);
            }
            if (polygons_outer.empty())
                continue;
            // Lines of sparse infill.
            const BoundingBox box = get_extents(polygons_outer);
            Polylines         lines;
            for (coord_t x = box.min.x() + 1000; x < box.max.x(); x += 300000)
                lines.emplace_back(Polyline(Point(x, box.min.y() - 1000), Point(x + 5000, box.max.y() + 1000)));
            out.polylines(intersection_pl(lines, polygons_inner));
            out.polylines(diff_pl(lines, polygons_outer));
        }
}

static void run(In &in, Out &out)
{
    using namespace Slic3r::ClipperLib;
    switch (int op = in.i(); op) {
    case 1:   // Clipper, closed paths to Paths
    case 2: { // Clipper, closed and open paths to PolyTree
        auto ct = in.e<ClipType>();
        auto sft = in.e<PolyFillType>(), cft = in.e<PolyFillType>();
        Clipper c;
        c.ReverseSolution(in.b());
        c.StrictlySimple(in.b());
        c.PreserveCollinear(in.b());
        out.i(c.AddPaths(in.paths(), ptSubject, true));
        out.i(c.AddPaths(in.paths(), ptClip, true));
        if (op == 1) {
            // The second run finds the state left by the first one.
            for (int k = 0; k < 2; ++k) {
                Paths solution;
                out.i(c.Execute(ct, solution, sft, cft));
                out.paths(solution);
                ct = ClipType((ct + 1) % 4);
            }
        } else {
            // GetBounds dereferences a null pointer once an open path was added.
            IntRect r = c.GetBounds();
            out.i(r.left); out.i(r.top); out.i(r.right); out.i(r.bottom);
            out.i(c.AddPaths(in.paths(), ptSubject, false));
            PolyTree solution;
            out.i(c.Execute(ct, solution, sft, cft));
            out.tree(solution);
            int n = 0;
            for (PolyNode *node = solution.GetFirst(); node; node = node->GetNext())
                ++n;
            out.i(n);
            Paths ps;
            PolyTreeToPaths(solution, ps); out.paths(ps);
            ClosedPathsFromPolyTree(solution, ps); out.paths(ps);
            OpenPathsFromPolyTree(solution, ps); out.paths(ps);
        }
        break;
    }
    case 3: { // Clipper with Z
        auto ct = in.e<CZ::ClipType>();
        auto sft = in.e<CZ::PolyFillType>(), cft = in.e<CZ::PolyFillType>();
        CZ::Clipper c;
        c.ReverseSolution(in.b());
        c.StrictlySimple(in.b());
        int mode = in.i();
        c.AddPaths(in.zpaths(), CZ::ptSubject, true);
        c.AddPaths(in.zpaths(), CZ::ptClip, true);
        c.AddPaths(in.zpaths(), CZ::ptSubject, false);
        ClipperZUtils::ClipperZIntersectionVisitor::Intersections intersections;
        ClipperZUtils::ClipperZIntersectionVisitor                visitor(intersections);
        CZ::Path log;
        if (mode == 0)
            c.ZFillFunction([&log](const CZ::IntPoint &a, const CZ::IntPoint &b, const CZ::IntPoint &c, const CZ::IntPoint &d, CZ::IntPoint &pt) {
                for (auto &q : {a, b, c, d, pt})
                    log.push_back(q);
                pt.z() = -int(log.size() / 5);
            });
        else
            c.ZFillFunction(visitor.clipper_callback());
        CZ::PolyTree solution;
        out.i(c.Execute(ct, solution, sft, cft));
        out.zchilds(solution);
        out.zpath(log);
        out.i(intersections.size());
        for (auto &pair : intersections) { out.i(pair.first); out.i(pair.second); }
        break;
    }
    case 4: { // ClipperOffset to Paths, to PolyTree and with another delta
        double        miter = in.d(), arc = in.d(), shortest = in.d(), delta = in.d(), delta2 = in.d();
        ClipperOffset co(miter, arc, shortest);
        for (int n = in.i(); n > 0; --n) {
            auto jt = in.e<JoinType>();
            auto et = in.e<EndType>();
            co.AddPath(in.path(), jt, et);
        }
        Paths    paths;
        PolyTree tree;
        co.Execute(paths, delta);
        out.paths(paths);
        co.Execute(tree, delta);
        out.tree(tree);
        co.Execute(paths, delta2);
        out.paths(paths);
        break;
    }
    case 5: { // SimplifyPolygon(s), CleanPolygon(s), Area, Orientation, PointInPolygon
        auto   fill     = in.e<PolyFillType>();
        double distance = in.d();
        Points points   = in.path();
        Paths  paths    = in.paths();
        out.paths(SimplifyPolygons(paths, fill));
        for (const Path &path : paths) {
            out.paths(SimplifyPolygon(path, fill));
            Path clean;
            CleanPolygon(path, clean, distance);
            out.path(clean);
            out.d(Area(path));
            out.i(Orientation(path));
            for (const Point &p : points)
                out.i(PointInPolygon(p, path));
        }
        // CleanPolygons does not resize its output.
        Paths clean(paths.size());
        CleanPolygons(paths, clean, distance);
        out.paths(clean);
        ReversePaths(paths);
        out.paths(paths);
        break;
    }
    case 6: { // std::sort with ties
        struct Item { int key, tag; };
        std::vector<Item> items(in.i());
        for (size_t k = 0; k < items.size(); ++k)
            items[k] = {in.i(), int(k)};
        std::sort(items.begin(), items.end(), [](const Item &a, const Item &b) { return a.key > b.key; });
        for (const Item &item : items)
            out.i(item.tag);
        break;
    }
    case 20: { // offset, offset_ex
        int    kind  = in.i();
        float  delta = in.f();
        auto   jt    = in.e<JoinType>();
        double miter = in.d();
        if (kind == KPolygon) {
            Polygon p = in.polygons().front();
            out.polygons(offset(p, delta, jt, miter));
            out.exs(offset_ex(p, delta, jt, miter));
        } else if (kind == KPolygons) {
            Polygons p = in.polygons();
            out.polygons(offset(p, delta, jt, miter));
            out.exs(offset_ex(p, delta, jt, miter));
        } else if (kind == KExPolygon) {
            ExPolygon p = in.exs().front();
            out.polygons(offset(p, delta, jt, miter));
            out.exs(offset_ex(p, delta, jt, miter));
        } else {
            ExPolygons p = in.exs();
            out.polygons(offset(p, delta, jt, miter));
            out.exs(offset_ex(p, delta, jt, miter));
        }
        break;
    }
    case 21: { // offset2, offset2_ex, closing, opening
        float      d1 = in.f(), d2 = in.f();
        auto       jt    = in.e<JoinType>();
        double     miter = in.d();
        ExPolygons p     = in.exs();
        out.polygons(offset2(p, d1, d2, jt, miter));
        out.exs(offset2_ex(p, d1, d2, jt, miter));
        d1 = std::abs(d1);
        d2 = std::abs(d2);
        Polygons ps = to_polygons(p);
        out.polygons(closing(ps, d1, d2, jt, miter));
        out.exs(closing_ex(ps, d1, d2, jt, miter));
        out.polygons(opening(ps, d1, d2, jt, miter));
        out.polygons(opening(p, d1, d2, jt, miter));
        out.exs(closing_ex(p, d1));
        out.exs(opening_ex(p, d1));
        out.polygons(union_safety_offset(ps));
        out.exs(union_safety_offset_ex(p));
        break;
    }
    case 22: { // diff, intersection and their _ex and _clipped variants
        bool sub_ex = in.b(), clip_ex = in.b();
        auto safety = in.b() ? ApplySafetyOffset::Yes : ApplySafetyOffset::No;
        ExPolygons es = in.exs(), ec = in.exs();
        Polygons   ps = to_polygons(es), pc = to_polygons(ec);
        if (sub_ex && clip_ex) {
            out.polygons(diff(es, ec, safety));
            out.polygons(intersection(es, ec, safety));
            out.exs(diff_ex(es, ec, safety));
            out.exs(intersection_ex(es, ec, safety));
            out.exs(diff_clipped(es, ec, safety));
            out.exs(xor_ex(es, ec, safety));
        } else if (sub_ex) {
            out.polygons(diff(es, pc, safety));
            out.polygons(intersection(es, pc, safety));
            out.exs(diff_ex(es, pc, safety));
            out.exs(intersection_ex(es, pc, safety));
            out.exs(diff_clipped(es, pc, safety));
        } else if (clip_ex) {
            out.polygons(diff(ps, ec, safety));
            out.exs(diff_ex(ps, ec, safety));
            out.exs(intersection_ex(ps, ec, safety));
        } else {
            out.polygons(diff(ps, pc, safety));
            out.polygons(intersection(ps, pc, safety));
            out.exs(diff_ex(ps, pc, safety));
            out.exs(intersection_ex(ps, pc, safety));
            out.polygons(diff_clipped(ps, pc, safety));
            out.polygons(intersection_clipped(ps, pc, safety));
        }
        break;
    }
    case 23: { // union_, union_ex, simplify_polygons, union_pt, top_level_islands
        auto       fill = in.e<PolyFillType>();
        ExPolygons ea = in.exs(), eb = in.exs();
        Polygons   pa = to_polygons(ea), pb = to_polygons(eb);
        out.polygons(union_(pa));
        out.polygons(union_(ea));
        out.polygons(union_(pa, fill));
        out.polygons(union_(pa, pb));
        if (! eb.empty())
            out.polygons(union_(pa, eb.front()));
        out.exs(union_ex(pa, fill));
        out.exs(union_ex(ea));
        out.exs(union_ex(ea, pb));
        out.exs(union_ex(ea, eb));
        break;
    }
    case 24: {
        Polygons p = in.polygons();
        out.polygons(simplify_polygons(p, false));
        out.polygons(simplify_polygons(p, true));
        out.exs(simplify_polygons_ex(p, false));
        out.exs(simplify_polygons_ex(p, true));
        VecOfPoints paths;
        for (const Polygon &q : p)
            paths.push_back(q.points);
        out.exs(ClipperPaths_to_Slic3rExPolygons(paths, false));
        out.exs(ClipperPaths_to_Slic3rExPolygons(paths, true));
        out.polygons(top_level_islands(p));
        break;
    }
    case 25: {
        Polygons p = in.polygons();
        out.tree(union_pt(p));
        out.polygons(union_pt_chained_outside_in(p));
        break;
    }
    case 26: { // open paths
        Polylines  s  = in.polylines();
        ExPolygons ec = in.exs();
        Polygons   pc = to_polygons(ec);
        out.polylines(diff_pl(s, pc));
        out.polylines(diff_pl(s, ec));
        out.polylines(intersection_pl(s, pc));
        out.polylines(intersection_pl(s, ec));
        if (! s.empty() && ! ec.empty()) {
            out.polylines(diff_pl(s.front(), ec.front()));
            out.polylines(intersection_pl(s.front(), ec.front()));
            out.i(ec.front().contains(s.front()));
            out.i(ec.front().contains(s));
        }
        Lines lines;
        for (const Polyline &pl : s)
            append(lines, pl.lines());
        out.lines(diff_ln(lines, pc));
        out.lines(intersection_ln(lines, pc));
        break;
    }
    case 27: {
        Polygons s = in.polygons(), c = in.polygons();
        out.polylines(diff_pl(s, c));
        out.polylines(intersection_pl(s, c));
        break;
    }
    case 28: { // offset of polylines, contour_to_polygons
        float     delta = in.f();
        auto      jt    = in.e<JoinType>();
        double    miter = in.d();
        auto      et    = in.e<EndType>();
        Polylines s     = in.polylines();
        out.polygons(offset(s, delta, jt, miter, et));
        out.polygons(offset(s.front(), delta));
        Polygons p;
        for (const Polyline &pl : s)
            p.emplace_back(pl.points);
        out.polygons(contour_to_polygons(p, delta, jt, miter));
        break;
    }
    case 29: { // variable offsets
        double                          miter = in.d();
        bool                            outer = in.b();
        ExPolygon                       e     = in.ex();
        std::vector<std::vector<float>> deltas(e.num_contours());
        for (size_t k = 0; k < deltas.size(); ++k)
            for (size_t n = e.contour_or_hole(k).size(); n > 0; --n)
                deltas[k].push_back(in.f());
        out.path(mittered_offset_path_scaled(e.contour.points, deltas.front(), miter));
        out.polygons(outer ? variable_offset_outer(e, deltas, miter) : variable_offset_inner(e, deltas, miter));
        out.exs(outer ? variable_offset_outer_ex(e, deltas, miter) : variable_offset_inner_ex(e, deltas, miter));
        break;
    }
    case 30: { // clip_clipper_polygon_with_subject_bbox
        BoundingBox bbox;
        bbox.min = in.p();
        bbox.max = in.p();
        bool       entire = in.b();
        ExPolygons e      = in.exs();
        Polygons   p      = to_polygons(e);
        out.polygons(ClipperUtils::clip_clipper_polygons_with_subject_bbox(p, bbox));
        out.polygons(ClipperUtils::clip_clipper_polygons_with_subject_bbox(e, bbox, entire));
        out.path(ClipperUtils::clip_clipper_polygon_with_subject_bbox(p.front(), bbox, entire).points);
        break;
    }
    case 40: { // Polygon and MultiPoint
        double  tolerance = in.d(), angle = in.d();
        Point   q = in.p();
        int     index = in.i();
        Polygon p(in.path());
        out.d(p.area());
        out.i(p.is_counter_clockwise());
        out.d(p.length());
        out.lines(p.lines());
        out.bbox(p.bounding_box());
        out.bbox(p.bounding_box().inflated(tolerance));
        out.p(p.bounding_box().center());
        out.p(p.centroid());
        out.path(p.split_at_index(index).points);
        out.p(p.point_projection(q));
        out.i(contains(p, q, true));
        out.i(contains(p, q, false));
        out.i(has_duplicate_points(p));
        out.path(MultiPoint::_douglas_peucker(p.points, tolerance));
        out.d(Polyline(p.points).length());
        out.polygons(p.simplify(tolerance));
        Polygon c = p;
        c.douglas_peucker(tolerance);
        out.path(c.points);
        c = p; out.i(c.remove_duplicate_points()); out.path(c.points);
        c = p; out.i(c.remove_colinear_points()); out.path(c.points);
        c = p; out.i(remove_same_neighbor(c)); out.path(c.points);
        c = p; out.i(remove_sticks(c)); out.path(c.points);
        c = p; remove_collinear(c); out.path(c.points);
        c = p; c.rotate(angle); out.path(c.points);
        c = p; c.rotate(angle, q); out.path(c.points);
        Polyline l(p.points);
        l.clip_end(tolerance * 10); out.path(l.points);
        l.points = p.points; l.clip_start(tolerance * 10); out.path(l.points);
        l.points = p.points; l.extend_end(tolerance); out.path(l.points);
        l.points = p.points; l.extend_start(tolerance); out.path(l.points);
        out.i(q.nearest_point_index(p.points));
        break;
    }
    case 41: { // lists of polygons and expolygons
        double     tolerance = in.d(), min_area = in.d();
        Point      q  = in.p();
        ExPolygons e  = in.exs();
        Polygons   ps = to_polygons(e), c;
        out.d(area(ps));
        out.bbox(get_extents(ps));
        out.i(contains(ps, q, true));
        out.i(contains(ps, q, false));
        out.i(has_duplicate_points(ps));
        out.polygons(polygons_simplify(ps, tolerance));
        c = ps; out.i(remove_same_neighbor(c)); out.polygons(c);
        c = ps; out.i(remove_sticks(c)); out.polygons(c);
        c = ps; out.i(remove_degenerate(c)); out.polygons(c);
        c = ps; out.i(remove_small(c, min_area)); out.polygons(c);
        c = ps; for (Polygon &p : c) p.make_clockwise();
        for (const Polygon &p : c)
            for (const Polygon &r : ps)
                out.i(polygons_match(p, r));
        out.d(area(e));
        out.bbox(get_extents(e));
        out.i(has_duplicate_points(e));
        out.exs(expolygons_simplify(e, tolerance));
        out.i(expolygons_contain(e, q));
        for (const ExPolygon &x : e) {
            out.polygons(x.simplify_p(tolerance));
            out.i(x.contains(q, true));
            out.i(x.contains(q, false));
            out.p(x.point_projection(q));
            for (const ExPolygon &y : e)
                out.i(x.overlaps(y));
        }
        ExPolygons t;
        t = e; out.i(remove_same_neighbor(t)); out.exs(t);
        t = e; for (ExPolygon &x : t) out.i(remove_sticks(x)); out.exs(t);
        t = e; out.i(remove_small_and_small_holes(t, min_area)); out.exs(t);
        t = e; for (ExPolygon &x : t) x.douglas_peucker(tolerance); out.exs(t);
        if (std::any_of(e.begin(), e.end(), [](const ExPolygon &x) { return x.contour.area() > 0; })) {
            t = e; keep_largest_contour_only(t); out.exs(t);
        }
        break;
    }
    case 42: { // Line and Point
        Points ps = in.path();
        for (size_t k = 0; k + 3 < ps.size(); k += 4) {
            Line  a(ps[k], ps[k + 1]), b(ps[k + 2], ps[k + 3]);
            Point x;
            bool  ok = a.intersection(b, &x);
            out.i(ok);
            if (ok)
                out.p(x);
            out.d(a.length());
            out.d(a.distance_to_squared(b.a));
            out.d(a.distance_to(b.b));
            out.d(Line::distance_to_infinite_squared(b.a, a.a, a.b));
            out.p(b.a.projection_onto(a));
            out.d(b.a.ccw(a.a, a.b));
        }
        break;
    }
    case 50: { // chain_points, chain_segments_greedy_constrained_reversals
        bool              near = in.b();
        Point             start = in.p();
        Points            points = in.path(), ends = in.path();
        std::vector<int>  could_reverse(ends.size() / 2);
        for (int &v : could_reverse)
            v = in.i();
        for (size_t idx : chain_points(points, near ? &start : nullptr))
            out.i(idx);
        for (auto &[idx, reverse] : oracle_chain_segments(ends, could_reverse, near ? &start : nullptr)) {
            out.i(idx);
            out.i(reverse);
        }
        break;
    }
    case 51: { // ClipperZUtils
        int        base = in.i();
        ExPolygons e    = in.exs();
        for (int open = 0; open < 2; ++open) {
            CZ::Paths ps = open ? ClipperZUtils::expolygons_to_zpaths<true>(e, base) : ClipperZUtils::expolygons_to_zpaths<false>(e, base);
            out.i(ps.size());
            for (const CZ::Path &p : ps) {
                out.zpath(p);
                out.path(ClipperZUtils::from_zpath<true>(p));
                out.path(ClipperZUtils::from_zpath<false>(p));
            }
        }
        out.i(base);
        break;
    }
    case LayerChain: layer_chain(in, out); break;
    default: throw std::runtime_error("unknown operation");
    }
}

// Results of a case that threw and of one that used more than TimeLimit seconds of the
// processor, which is an endless loop in Clipper.
static constexpr int32_t Threw     = int32_t(0x80000000);
static constexpr int32_t Hung      = int32_t(0x80000001);
static constexpr int     TimeLimit = 2;

static sigjmp_buf hung;
static void       on_alarm(int) { siglongjmp(hung, 1); }
static void       limit_time(int seconds)
{
    itimerval timer{{0, 0}, {seconds, 0}};
    setitimer(ITIMER_VIRTUAL, &timer, nullptr);
}

int main()
{
    signal(SIGVTALRM, on_alarm);
    const bool flush = getenv("ORACLE_FLUSH") != nullptr; // to find a case that crashes
    int32_t n;
    while (fread(&n, 4, 1, stdin) == 1) {
        In in;
        in.w.resize(n);
        if (fread(in.w.data(), 4, n, stdin) != size_t(n))
            return 1;
        Out out;
        out.w.push_back(0);
        if (sigsetjmp(hung, 1) == 0) {
            limit_time(in.w.front() == LayerChain ? 0 : TimeLimit);
            try {
                run(in, out);
            } catch (const std::exception &e) {
                fprintf(stderr, "operation %d: %s\n", in.w.front(), e.what());
                out.w = {0, Threw};
            }
            limit_time(0);
        } else {
            fprintf(stderr, "operation %d hung\n", in.w.front());
            out.w = {0, Hung};
        }
        out.w.front() = int32_t(out.w.size() - 1);
        if (fwrite(out.w.data(), 4, out.w.size(), stdout) != out.w.size())
            return 1;
        if (flush)
            fflush(stdout);
    }
    return 0;
}
