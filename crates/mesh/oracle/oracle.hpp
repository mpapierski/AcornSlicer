// SPDX-License-Identifier: AGPL-3.0-only
#pragma once
#include <cstdint>
#include <cstdio>
#include <vector>
#include "libslic3r/TriangleMesh.hpp"

// Little-endian stream shared with crates/mesh/examples/oracle_dump.rs.
struct Writer
{
    FILE *file;
    void raw(const void *p, size_t n) { fwrite(p, 1, n, file); }
    void tag(const char *t) { raw(t, 4); }
    void i32(int32_t v) { raw(&v, 4); }
    void f32(float v) { raw(&v, 4); }
    void f64(double v) { raw(&v, 8); }
    void points(const Slic3r::Points &pts)
    {
        i32(pts.size());
        for (const Slic3r::Point &p : pts) {
            i32(p.x());
            i32(p.y());
        }
    }
};

bool dump_import(Writer &out, const char *path, Slic3r::TriangleMesh &mesh);
void dump_sections(Writer &out, const indexed_triangle_set &its, const std::vector<float> &zs, const Slic3r::Transform3d &trafo);
void dump_regions(Writer &out, const indexed_triangle_set &its, const std::vector<float> &zs, const Slic3r::Transform3d &trafo);
