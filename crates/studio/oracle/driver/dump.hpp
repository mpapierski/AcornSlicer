// SPDX-License-Identifier: AGPL-3.0-or-later
// Observation only: nothing here may change what libslic3r computes.
#pragma once

#include <cstddef>
#include <cstdint>
#include <initializer_list>
#include <string>
#include <utility>
#include <vector>

#include "libslic3r/ExPolygon.hpp"
#include "libslic3r/ExtrusionEntity.hpp"
#include "libslic3r/ExtrusionEntityCollection.hpp"
#include "libslic3r/Flow.hpp"
#include "libslic3r/Line.hpp"
#include "libslic3r/Point.hpp"
#include "libslic3r/Polygon.hpp"
#include "libslic3r/Polyline.hpp"
#include "libslic3r/Surface.hpp"
#include "libslic3r/SurfaceCollection.hpp"

namespace oracle {

// steps: empty selects all of them. Layers are zero-based and inclusive.
void configure(const std::string &path, const std::vector<std::string> &steps, int first_layer, int last_layer);
bool on(const char *step);
bool on(const char *step, int layer);
// Safe from parallel loops, as long as one layer is handled by one thread.
void emit(const char *step, int layer, int region, const char *type, std::string json);
// Writes what is buffered ordered by layer. Call from serial code only.
void barrier();
void close();

// Maps the indices of the slicing planes handed to slice_mesh() to layers.
// Outside of the scope slice_mesh() is not observed.
class SliceScope
{
public:
    explicit SliceScope(std::vector<size_t> layers);
    ~SliceScope();
    static bool active();
    static int  layer(size_t plane);
};

std::string number(double value); // %.17g, null when not finite
std::string number(float value);  // %.9g
std::string number(int64_t value);
inline std::string number(int value) { return number(int64_t(value)); }
inline std::string number(unsigned value) { return number(int64_t(value)); }
inline std::string number(size_t value) { return number(int64_t(value)); }
inline std::string boolean(bool value) { return value ? "true" : "false"; }
std::string quote(const std::string &value);
std::string object(std::initializer_list<std::pair<const char *, std::string>> fields);
std::string array(const std::vector<std::string> &items);

std::string json(const Slic3r::Point &value);
std::string json(const Slic3r::Vec2f &value);
std::string json(const Slic3r::Vec3f &value);
std::string json(const Slic3r::Vec2d &value);
std::string json(const Slic3r::Vec3d &value);
std::string json(const Slic3r::Vec3i &value);
std::string json(const Slic3r::Points &value);
std::string json(const Slic3r::Polygon &value);
std::string json(const Slic3r::Polyline &value);
std::string json(const Slic3r::ExPolygon &value);
std::string json(const Slic3r::Polygons &value);
std::string json(const Slic3r::Polylines &value);
std::string json(const Slic3r::ExPolygons &value);
std::string json(const Slic3r::Surface &value);
std::string json(const Slic3r::Surfaces &value);
inline std::string json(const Slic3r::SurfaceCollection &value) { return json(value.surfaces); }
std::string json(const Slic3r::Flow &value);
std::string json(const Slic3r::ExtrusionEntity &value);
std::string json(const Slic3r::ExtrusionEntitiesPtr &value);

const char *name(Slic3r::ExtrusionRole value);
const char *name(Slic3r::SurfaceType value);

} // namespace oracle

#define ORACLE_DUMP(step, layer, region, type, value)                                        \
    do {                                                                                     \
        if (oracle::on(step, layer))                                                         \
            oracle::emit(step, layer, region, type, oracle::json(value));                    \
    } while (0)
