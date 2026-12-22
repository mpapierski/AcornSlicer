// SPDX-License-Identifier: AGPL-3.0-only
// Compiles Studio v02.09.02.62 TriangleMesh.cpp unchanged and dumps the
// admesh state that its static import repair leaves behind.
#include <atomic>
#include <boost/filesystem.hpp>
#include <functional>
// Model.hpp only names these types. The rest of the header needs OCCT.
#define slic3r_Format_STEP_hpp_
namespace fs = boost::filesystem;
namespace Slic3r {
struct StepImportTreeNode {};
struct Step {};
typedef std::function<void(int, int, int, bool &)> ImportStepProgressFn;
typedef std::function<void(bool)> StepIsUtf8Fn;
}
#include "libslic3r/TriangleMesh.cpp"

#include "oracle.hpp"

using namespace Slic3r;

bool dump_import(Writer &out, const char *path, TriangleMesh &mesh)
{
    stl_file stl;
    if (! stl_open(&stl, path)) {
        out.tag("FAIL");
        return false;
    }
    trianglemesh_repair_on_import(stl);
    const stl_stats &s = stl.stats;
    out.tag("ADMS");
    out.i32(s.number_of_facets);
    for (uint32_t i = 0; i < s.number_of_facets; ++ i) {
        const stl_facet &f = stl.facet_start[i];
        for (int j = 0; j < 3; ++ j)
            for (int k = 0; k < 3; ++ k)
                out.f32(f.vertex[j](k));
        for (int k = 0; k < 3; ++ k)
            out.f32(f.normal(k));
        for (int k = 0; k < 3; ++ k)
            out.i32(stl.neighbors_start[i].neighbor[k]);
        for (int k = 0; k < 3; ++ k)
            out.i32(stl.neighbors_start[i].which_vertex_not[k]);
    }
    for (int k = 0; k < 3; ++ k) {
        out.f32(s.min(k));
        out.f32(s.max(k));
        out.f32(s.size(k));
    }
    out.f32(s.bounding_diameter);
    out.f32(s.shortest_edge);
    out.f32(s.volume);
    for (int v : { s.connected_edges, s.connected_facets_1_edge, s.connected_facets_2_edge, s.connected_facets_3_edge,
                   s.facets_w_1_bad_edge, s.facets_w_2_bad_edge, s.facets_w_3_bad_edge, s.original_num_facets, s.edges_fixed,
                   s.degenerate_facets, s.facets_removed, s.facets_reversed, s.backwards_edges, s.normals_fixed, s.number_of_parts })
        out.i32(v);

    // The public entry point repeats the import on its own copy.
    if (! mesh.ReadSTLFile(path, true)) {
        out.tag("FAIL");
        return false;
    }
    out.tag("ITS ");
    out.i32(mesh.its.vertices.size());
    for (const stl_vertex &v : mesh.its.vertices)
        for (int k = 0; k < 3; ++ k)
            out.f32(v(k));
    out.i32(mesh.its.indices.size());
    for (const stl_triangle_vertex_indices &t : mesh.its.indices)
        for (int k = 0; k < 3; ++ k)
            out.i32(t(k));
    const TriangleMeshStats &m = mesh.stats();
    for (int k = 0; k < 3; ++ k) {
        out.f32(m.min(k) + 0.f); // no negative zero
        out.f32(m.max(k) + 0.f);
    }
    out.f32(m.volume);
    out.i32(m.number_of_parts);
    out.i32(m.open_edges);
    out.i32(m.non_manifold_edges);
    const MeshDiagnosticStats d = its_edge_diagnostics(mesh.its);
    out.i32(d.same_direction_edges);
    return true;
}
