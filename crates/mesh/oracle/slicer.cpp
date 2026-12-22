// SPDX-License-Identifier: AGPL-3.0-only
// Compiles Studio v02.09.02.62 TriangleMeshSlicer.cpp unchanged and dumps
// the state of its static functions. parallel_for runs in one block, so
// lines keep the facet order that crates/mesh fixes.
#include <tbb/parallel_for.h>
namespace tbb {
template<class Range, class Body> void acorn_serial_for(const Range &range, const Body &body) { body(range); }
}
#define parallel_for acorn_serial_for
#include "libslic3r/TriangleMeshSlicer.cpp"
#undef parallel_for

#include "oracle.hpp"

using namespace Slic3r;

void dump_sections(Writer &out, const indexed_triangle_set &its, const std::vector<float> &zs, const Transform3d &trafo)
{
    MeshSlicingParams params;
    params.trafo = trafo;
    const std::vector<Vec3i> edges = its_face_edge_ids(its);
    out.tag("EDGE");
    out.i32(edges.size());
    for (const Vec3i &e : edges)
        for (int i = 0; i < 3; ++ i)
            out.i32(e(i));

    const std::vector<stl_vertex> vertices = transform_mesh_vertices_for_slicing(its, trafo);
    out.tag("SCAL");
    for (const stl_vertex &v : vertices)
        for (int i = 0; i < 3; ++ i)
            out.f32(v(i) + 0.f); // no negative zero

    std::vector<IntersectionLines> lines = slice_make_lines(
        vertices, [](const Vec3f &p) { return p; }, its.indices, edges, zs, []() {});
    out.tag("LINE");
    for (const IntersectionLines &layer : lines) {
        out.i32(layer.size());
        for (const IntersectionLine &l : layer)
            for (int v : { l.a.x(), l.a.y(), l.b.x(), l.b.y(), l.a_id, l.b_id, l.edge_a_id, l.edge_b_id })
                out.i32(v);
    }

    // The public entry point is the reference for the loops.
    const std::vector<Polygons> layers = slice_mesh(its, zs, params, []() {});
    out.tag("LOOP");
    for (const Polygons &loops : layers) {
        out.i32(loops.size());
        for (const Polygon &loop : loops)
            out.points(loop.points);
    }

    // make_loops drops the polylines it cannot close. Repeat its five calls
    // to report them, and prove that the repetition is the same function.
    out.tag("OPEN");
    size_t joined = 0, dropped = 0;
    for (size_t i = 0; i < lines.size(); ++ i) {
        Polygons loops;
        std::vector<OpenPolyline> open;
        chain_lines_by_triangle_connectivity(lines[i], loops, open);
        const size_t chains = open.size();
        chain_open_polylines_exact(open, loops, false);
        chain_open_polylines_exact(open, loops, true);
        chain_open_polylines_close_gaps(open, loops, 2., false);
        chain_open_polylines_close_gaps(open, loops, 2., true);
        if (loops != layers[i]) {
            fprintf(stderr, "repeated make_loops differs on plane %zu\n", i);
            exit(3);
        }
        size_t left = 0;
        for (const OpenPolyline &o : open)
            left += ! o.consumed;
        joined += chains > 0;
        dropped += left > 0;
        out.i32(left);
        for (const OpenPolyline &o : open)
            if (! o.consumed)
                out.points(o.points);
    }
    printf("%zu triangles, %zu planes, %zu with open chains, %zu with chains left open\n", its.indices.size(), zs.size(), joined, dropped);
}

// What Print makes of the loops, as rings in the same frame: the union of
// make_expolygons, then the result of slice_mesh_ex with the parameters of
// PrintObjectSlice.cpp:200-213 for the reference configuration.
void dump_regions(Writer &out, const indexed_triangle_set &its, const std::vector<float> &zs, const Transform3d &trafo)
{
    MeshSlicingParamsEx params;
    params.trafo = trafo;
    params.mode = params.mode_below = MeshSlicingParams::SlicingMode::Regular;
    params.closing_radius = 0.049f;
    params.resolution = 0.0025;
    auto islands = [&out](const ExPolygons &layer) {
        size_t rings = 0;
        for (const ExPolygon &island : layer)
            rings += 1 + island.holes.size();
        out.i32(rings);
        for (const ExPolygon &island : layer) {
            out.points(island.contour.points);
            for (const Polygon &hole : island.holes)
                out.points(hole.points);
        }
    };
    out.tag("UNIO");
    for (const Polygons &loops : slice_mesh(its, zs, params, []() {}))
        islands(union_ex(loops, ClipperLib::pftNonZero));
    out.tag("REGN");
    for (const ExPolygons &layer : slice_mesh_ex(its, zs, params, []() {}))
        islands(layer);
}
