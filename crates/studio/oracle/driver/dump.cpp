// SPDX-License-Identifier: AGPL-3.0-or-later
#include "dump.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <mutex>
#include <set>
#include <typeinfo>

using namespace Slic3r;

namespace oracle {
namespace {

struct Record
{
    int         layer;
    std::string line;
};

struct State
{
    std::FILE            *file = nullptr;
    std::set<std::string> steps;
    int                   first = 0;
    int                   last  = 0;
    std::mutex            mutex;
    std::vector<Record>   pending;
} state;

bool                scope_active = false;
std::vector<size_t> scope_layers;

template<class Range> std::string list(const Range &items)
{
    std::string out = "[";
    bool        first = true;
    for (const auto &item : items) {
        if (!first)
            out += ',';
        first = false;
        out += json(item);
    }
    return out + "]";
}

template<class T, int N> std::string vector(const Eigen::Matrix<T, N, 1, Eigen::DontAlign> &value)
{
    std::string out = "[";
    for (int i = 0; i < N; ++i)
        out += (i ? "," : "") + number(value(i));
    return out + "]";
}

const char *name(EMovePathType value)
{
    switch (value) {
    case EMovePathType::Noop_move: return "Noop_move";
    case EMovePathType::Linear_move: return "Linear_move";
    case EMovePathType::Arc_move_cw: return "Arc_move_cw";
    case EMovePathType::Arc_move_ccw: return "Arc_move_ccw";
    case EMovePathType::Count: break;
    }
    return "Count";
}

std::string fitting(const std::vector<PathFittingData> &values)
{
    std::vector<std::string> out;
    for (const PathFittingData &value : values) {
        const bool        arc = value.path_type == EMovePathType::Arc_move_cw || value.path_type == EMovePathType::Arc_move_ccw;
        const ArcSegment &a   = value.arc_data;
        out.push_back(object({
            {"start", number(value.start_point_index)},
            {"end", number(value.end_point_index)},
            {"type", quote(name(value.path_type))},
            {"arc", !arc ? "null" : object({
                {"center", json(a.center)},
                {"radius", number(a.radius)},
                {"length", number(a.length)},
                {"angle", number(a.angle_radians)},
                {"polar_start", number(a.polar_start_theta)},
                {"polar_end", number(a.polar_end_theta)},
                {"start_point", json(a.start_point)},
                {"end_point", json(a.end_point)},
                {"is_arc", boolean(a.is_arc)},
            })},
        }));
    }
    return array(out);
}

std::string path(const ExtrusionPath &value, const char *kind)
{
    std::string sloped = "null";
    if (const auto *slope = dynamic_cast<const ExtrusionPathSloped *>(&value))
        sloped = object({
            {"begin_z_ratio", number(slope->slope_begin.z_ratio)},
            {"begin_e_ratio", number(slope->slope_begin.e_ratio)},
            {"begin_speed", number(slope->slope_begin.speed_record)},
            {"end_z_ratio", number(slope->slope_end.z_ratio)},
            {"end_e_ratio", number(slope->slope_end.e_ratio)},
            {"end_speed", number(slope->slope_end.speed_record)},
        });
    return object({
        {"kind", quote(kind)},
        {"role", quote(oracle::name(value.role()))},
        {"mm3_per_mm", number(value.mm3_per_mm)},
        {"width", number(value.width)},
        {"height", number(value.height)},
        {"overhang_degree", number(value.overhang_degree)},
        {"curve_degree", number(value.curve_degree)},
        {"smooth_speed", number(value.smooth_speed)},
        {"no_extrusion", boolean(const_cast<ExtrusionPath &>(value).is_force_no_extrusion())},
        {"can_reverse", boolean(value.can_reverse())},
        {"customize_flag", number(int(value.get_customize_flag()))},
        {"cooling_node", number(value.get_cooling_node())},
        {"slope", sloped},
        {"points", json(value.polyline.points)},
        {"fitting", fitting(value.polyline.fitting_result)},
    });
}

std::string paths(const ExtrusionPaths &values)
{
    std::vector<std::string> out;
    for (const ExtrusionPath &value : values)
        out.push_back(path(value, "path"));
    return array(out);
}

} // namespace

void configure(const std::string &path, const std::vector<std::string> &steps, int first_layer, int last_layer)
{
    state.file = std::fopen(path.c_str(), "w");
    if (state.file == nullptr) {
        std::perror(path.c_str());
        std::exit(2);
    }
    state.steps = std::set<std::string>(steps.begin(), steps.end());
    state.first = first_layer;
    state.last  = last_layer;
}

bool on(const char *step) { return state.file != nullptr && (state.steps.empty() || state.steps.count(step) != 0); }

// Records of a whole object carry the layer -1 and pass every layer filter.
bool on(const char *step, int layer) { return on(step) && (layer < 0 || (layer >= state.first && layer <= state.last)); }

void emit(const char *step, int layer, int region, const char *type, std::string json)
{
    std::string line = "{\"step\":\"" + std::string(step) + "\",\"layer\":" + number(layer) + ",\"region\":" + number(region) +
                       ",\"type\":\"" + type + "\",\"data\":" + std::move(json) + "}\n";
    std::lock_guard<std::mutex> lock(state.mutex);
    state.pending.push_back({layer, std::move(line)});
}

void barrier()
{
    if (state.file == nullptr)
        return;
    std::lock_guard<std::mutex> lock(state.mutex);
    std::stable_sort(state.pending.begin(), state.pending.end(), [](const Record &a, const Record &b) { return a.layer < b.layer; });
    for (const Record &record : state.pending)
        if (std::fwrite(record.line.data(), 1, record.line.size(), state.file) != record.line.size()) {
            std::perror("dump");
            std::abort();
        }
    state.pending.clear();
}

void close()
{
    barrier();
    if (state.file != nullptr && std::fclose(state.file) != 0) {
        std::perror("dump");
        std::abort();
    }
    state.file = nullptr;
}

SliceScope::SliceScope(std::vector<size_t> layers)
{
    scope_layers = std::move(layers);
    scope_active = true;
}
SliceScope::~SliceScope() { scope_active = false; }
bool SliceScope::active() { return scope_active; }
int  SliceScope::layer(size_t plane) { return int(scope_layers.at(plane)); }

std::string number(double value)
{
    if (!std::isfinite(value))
        return "null";
    char buffer[40];
    std::snprintf(buffer, sizeof(buffer), "%.17g", value);
    return buffer;
}
std::string number(float value)
{
    if (!std::isfinite(value))
        return "null";
    char buffer[40];
    std::snprintf(buffer, sizeof(buffer), "%.9g", double(value));
    return buffer;
}
std::string number(int64_t value) { return std::to_string(value); }

std::string quote(const std::string &value)
{
    std::string out = "\"";
    for (char c : value)
        if (c == '"' || c == '\\')
            (out += '\\') += c;
        else if (static_cast<unsigned char>(c) < 0x20) {
            char buffer[8];
            std::snprintf(buffer, sizeof(buffer), "\\u%04x", unsigned(c));
            out += buffer;
        } else
            out += c;
    return out + "\"";
}

std::string object(std::initializer_list<std::pair<const char *, std::string>> fields)
{
    std::string out = "{";
    bool        first = true;
    for (const auto &field : fields) {
        if (!first)
            out += ',';
        first = false;
        out += '"';
        out += field.first;
        out += "\":";
        out += field.second;
    }
    return out + "}";
}

std::string array(const std::vector<std::string> &items)
{
    std::string out = "[";
    for (size_t i = 0; i < items.size(); ++i) {
        if (i != 0)
            out += ',';
        out += items[i];
    }
    return out + "]";
}

std::string json(const Point &value) { return "[" + number(int64_t(value.x())) + "," + number(int64_t(value.y())) + "]"; }
std::string json(const Vec2f &value) { return vector(value); }
std::string json(const Vec3f &value) { return vector(value); }
std::string json(const Vec2d &value) { return vector(value); }
std::string json(const Vec3d &value) { return vector(value); }
std::string json(const Vec3i &value) { return vector(value); }
std::string json(const Points &value) { return list(value); }
std::string json(const Polygon &value) { return json(value.points); }
std::string json(const Polyline &value) { return json(value.points); }
std::string json(const ExPolygon &value)
{
    std::string out = "[" + json(value.contour);
    for (const Polygon &hole : value.holes)
        out += "," + json(hole);
    return out + "]";
}
std::string json(const Polygons &value) { return list(value); }
std::string json(const Polylines &value) { return list(value); }
std::string json(const ExPolygons &value) { return list(value); }
std::string json(const Surface &value)
{
    std::vector<std::string> holes;
    for (auto hole : value.holes_circle_compensation)
        holes.push_back(number(hole));
    return object({
        {"surface_type", quote(name(value.surface_type))},
        {"thickness", number(value.thickness)},
        {"thickness_layers", number(int(value.thickness_layers))},
        {"bridge_angle", number(value.bridge_angle)},
        {"extra_perimeters", number(int(value.extra_perimeters))},
        {"counter_circle_compensation", boolean(value.counter_circle_compensation)},
        {"holes_circle_compensation", array(holes)},
        {"expolygon", json(value.expolygon)},
    });
}
std::string json(const Surfaces &value) { return list(value); }
std::string json(const Flow &value)
{
    return object({
        {"width", number(value.width())},
        {"height", number(value.height())},
        {"spacing", number(value.spacing())},
        {"nozzle_diameter", number(value.nozzle_diameter())},
        {"bridge", boolean(value.bridge())},
        {"mm3_per_mm", number(value.mm3_per_mm())},
    });
}
std::string json(const ExtrusionEntity &value)
{
    if (const auto *collection = dynamic_cast<const ExtrusionEntityCollection *>(&value))
        return object({
            {"kind", quote("collection")},
            {"no_sort", boolean(collection->no_sort)},
            {"cooling_node", number(collection->get_cooling_node())},
            {"entities", json(collection->entities)},
        });
    if (const auto *loop = dynamic_cast<const ExtrusionLoop *>(&value))
        return object({
            {"kind", quote("loop")},
            {"loop_role", number(int(loop->loop_role()))},
            {"customize_flag", number(int(loop->get_customize_flag()))},
            {"cooling_node", number(loop->get_cooling_node())},
            {"paths", paths(loop->paths)},
        });
    if (const auto *multi = dynamic_cast<const ExtrusionMultiPath *>(&value))
        return object({
            {"kind", quote("multipath")},
            {"can_reverse", boolean(multi->can_reverse())},
            {"cooling_node", number(multi->get_cooling_node())},
            {"paths", paths(multi->paths)},
        });
    if (const auto *single = dynamic_cast<const ExtrusionPath *>(&value))
        return path(*single, "path");
    std::fprintf(stderr, "oracle: unknown extrusion entity %s\n", typeid(value).name());
    std::abort();
}
std::string json(const ExtrusionEntitiesPtr &value)
{
    std::vector<std::string> out;
    for (const ExtrusionEntity *entity : value)
        out.push_back(json(*entity));
    return array(out);
}

const char *name(ExtrusionRole value)
{
    static constexpr const char *names[] = {
        "erNone", "erPerimeter", "erExternalPerimeter", "erOverhangPerimeter", "erInternalInfill", "erSolidInfill",
        "erFloatingVerticalShell", "erTopSolidInfill", "erBottomSurface", "erIroning", "erBridgeInfill", "erGapFill",
        "erSkirt", "erBrim", "erSupportMaterial", "erSupportMaterialInterface", "erSupportTransition", "erSupportIroning",
        "erWipeTower", "erCustom", "erFlush", "erMixed"};
    static_assert(sizeof(names) / sizeof(names[0]) == size_t(erCount));
    return names[size_t(value)];
}

const char *name(SurfaceType value)
{
    static constexpr const char *names[] = {
        "stTop", "stBottom", "stBottomBridge", "stInternal", "stFloatingVerticalShell", "stInternalSolid", "stSubTop",
        "stInternalBridge", "stInternalVoid", "stPerimeter", "stCount"};
    static_assert(sizeof(names) / sizeof(names[0]) == size_t(stCount) + 1);
    return names[size_t(value)];
}

} // namespace oracle
