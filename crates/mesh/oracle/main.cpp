// SPDX-License-Identifier: AGPL-3.0-only
// oracle <part.stl> <planes, f32 little endian> <output>
// oracle regions <part.stl> <planes> <output>
#include <cfloat>
#include <fstream>
#include <iterator>
#include "libslic3r/Point.hpp"
#include "oracle.hpp"

using namespace Slic3r;

// PrintObject.cpp:90, Print.hpp:421 and PrintObjectSlice.cpp:79 for an STL
// placed on the bed without rotation or scale.
static Transform3d object_trafo(TriangleMesh &mesh, Point &center_offset)
{
    // ModelVolume::center_geometry_after_creation, Model.cpp:3527.
    Vec3d volume_offset = Vec3d::Zero();
    Vec3d shift = mesh.bounding_box().center();
    if (! shift.isApprox(Vec3d::Zero())) {
        mesh.translate(-(float) shift(0), -(float) shift(1), -(float) shift(2));
        volume_offset += shift;
    }
    Transform3d volume = Transform3d::Identity();
    volume.translate(volume_offset);
    // ModelObject::ensure_on_bed with get_instance_min_z's mesh branch.
    double min_z = DBL_MAX;
    for (const stl_vertex &v : mesh.its.vertices)
        min_z = std::min(min_z, (volume * v.cast<double>()).z());
    Transform3d trafo = Transform3d::Identity();
    trafo.translate(Vec3d(0., 0., -min_z));
    const Vec3d center = mesh.transformed_bounding_box(volume).center();
    center_offset = Point::new_scale(center.x(), center.y());
    trafo.pretranslate(Vec3d(- unscale<double>(center_offset.x()), - unscale<double>(center_offset.y()), 0));
    return trafo * volume;
}

int main(int argc, char **argv)
{
    const bool regions = argc == 5 && strcmp(argv[1], "regions") == 0;
    if (regions)
        ++ argv;
    else if (argc != 4)
        return 2;
    std::ifstream planes(argv[2], std::ios::binary);
    const std::vector<char> bytes{ std::istreambuf_iterator<char>(planes), {} };
    std::vector<float> zs(bytes.size() / 4);
    memcpy(zs.data(), bytes.data(), zs.size() * 4);
    Writer out{ fopen(argv[3], "wb") };
    TriangleMesh mesh;
    if (regions) {
        if (mesh.ReadSTLFile(argv[1], true) && ! mesh.its.indices.empty()) {
            Point center_offset;
            const Transform3d trafo = object_trafo(mesh, center_offset);
            dump_regions(out, mesh.its, zs, trafo);
        }
    } else if (dump_import(out, argv[1], mesh) && ! mesh.its.indices.empty()) {
        Point center_offset;
        const Transform3d trafo = object_trafo(mesh, center_offset);
        out.tag("TRAF");
        for (int i = 0; i < 3; ++ i)
            out.f64(trafo.translation()(i));
        out.i32(center_offset.x());
        out.i32(center_offset.y());
        dump_sections(out, mesh.its, zs, trafo);
    }
    fclose(out.file);
}
