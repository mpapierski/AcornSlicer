// SPDX-License-Identifier: AGPL-3.0-or-later
// Single functions of the pinned Studio sources behind a line protocol:
// one JSON request per line on stdin, one JSON answer per line on stdout.
// Overloads differ in Studio, so the shape's key selects the overload.
#include <functional>
#include <iostream>
#include <map>
#include <memory>
#include <stdexcept>
#include <string>
#include <variant>

#include "nlohmann/json.hpp"

#include "libslic3r/libslic3r.h"
#include "libslic3r/ArcFitter.hpp"
#include "libslic3r/BridgeDetector.hpp"
#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/ElephantFootCompensation.hpp"
#include "libslic3r/ExPolygon.hpp"
#include "libslic3r/Fill/FillBase.hpp"
#include "libslic3r/Fill/FillConcentricInternal.hpp"
#include "libslic3r/Fill/FillFloatingConcentric.hpp"
#include "libslic3r/Geometry/ConvexHull.hpp"
#include "libslic3r/Log.hpp"
#include "libslic3r/PrintConfig.hpp"
#include "libslic3r/RegionExpansion.hpp"
#include "libslic3r/ShortestPath.hpp"
#include "libslic3r/Surface.hpp"

#include "dump.hpp"

using namespace Slic3r;
using Json = nlohmann::json;

namespace {

Point point(const Json &j) { return Point(j.at(0).get<coord_t>(), j.at(1).get<coord_t>()); }
Points points(const Json &j)
{
    Points out;
    out.reserve(j.size());
    for (const Json &p : j)
        out.push_back(point(p));
    return out;
}
Polygons polygons(const Json &j)
{
    Polygons out;
    for (const Json &p : j)
        out.emplace_back(points(p));
    return out;
}
Polylines polylines(const Json &j)
{
    Polylines out;
    for (const Json &p : j)
        out.emplace_back(points(p));
    return out;
}
ExPolygon expolygon(const Json &j)
{
    ExPolygon out;
    out.contour = Polygon(points(j.at(0)));
    for (size_t i = 1; i < j.size(); ++i)
        out.holes.emplace_back(points(j.at(i)));
    return out;
}
ExPolygons expolygons(const Json &j)
{
    ExPolygons out;
    for (const Json &e : j)
        out.push_back(expolygon(e));
    return out;
}

using Region = std::variant<Polygons, ExPolygons>;
Region region(const Json &j)
{
    if (j.contains("polygons"))
        return polygons(j.at("polygons"));
    if (j.contains("expolygons"))
        return expolygons(j.at("expolygons"));
    throw std::invalid_argument("a region is {\"polygons\":...} or {\"expolygons\":...}");
}

Slic3r::ClipperLib::JoinType join(const Json &r, Slic3r::ClipperLib::JoinType fallback)
{
    if (!r.contains("join"))
        return fallback;
    const std::string s = r.at("join");
    if (s == "square") return Slic3r::ClipperLib::jtSquare;
    if (s == "round") return Slic3r::ClipperLib::jtRound;
    if (s == "miter") return Slic3r::ClipperLib::jtMiter;
    throw std::invalid_argument("join is square, round or miter");
}
Slic3r::ClipperLib::PolyFillType fill_type(const Json &r, const char *key)
{
    const std::string s = r.value(key, std::string("nonzero"));
    if (s == "nonzero") return Slic3r::ClipperLib::pftNonZero;
    if (s == "evenodd") return Slic3r::ClipperLib::pftEvenOdd;
    if (s == "positive") return Slic3r::ClipperLib::pftPositive;
    if (s == "negative") return Slic3r::ClipperLib::pftNegative;
    throw std::invalid_argument("fill is nonzero, evenodd, positive or negative");
}
Slic3r::ClipperLib::EndType end_type(const Json &r)
{
    const std::string s = r.value("end", std::string("closed_polygon"));
    if (s == "closed_polygon") return Slic3r::ClipperLib::etClosedPolygon;
    if (s == "closed_line") return Slic3r::ClipperLib::etClosedLine;
    if (s == "open_butt") return Slic3r::ClipperLib::etOpenButt;
    if (s == "open_square") return Slic3r::ClipperLib::etOpenSquare;
    if (s == "open_round") return Slic3r::ClipperLib::etOpenRound;
    throw std::invalid_argument("unknown end type");
}
ApplySafetyOffset safety(const Json &r) { return r.value("safety", false) ? ApplySafetyOffset::Yes : ApplySafetyOffset::No; }
float delta(const Json &r, const char *key = "delta") { return r.at(key).get<float>(); }

std::string tree(const Slic3r::ClipperLib::PolyNode &node)
{
    std::vector<std::string> children;
    for (const Slic3r::ClipperLib::PolyNode *child : node.Childs)
        children.push_back(tree(*child));
    return oracle::object({{"contour", oracle::json(Points(node.Contour.begin(), node.Contour.end()))},
                           {"hole", oracle::boolean(node.IsHole())}, {"open", oracle::boolean(node.IsOpen())}, {"children", oracle::array(children)}});
}

Slic3r::ClipperLib::Paths paths(const Json &j)
{
    Slic3r::ClipperLib::Paths out;
    for (const Json &p : j) {
        out.emplace_back();
        for (const Json &q : p)
            out.back().emplace_back(q.at(0).get<Slic3r::ClipperLib::cInt>(), q.at(1).get<Slic3r::ClipperLib::cInt>());
    }
    return out;
}
std::string paths(const Slic3r::ClipperLib::Paths &value)
{
    std::vector<std::string> out;
    for (const Slic3r::ClipperLib::Path &p : value)
        out.push_back(oracle::json(Points(p.begin(), p.end())));
    return oracle::array(out);
}

// Slic3r::ClipperLib::Clipper as is.
std::string clipper(const Json &r)
{
    const std::string kind = r.at("clip_type");
    Slic3r::ClipperLib::ClipType type = kind == "intersection" ? Slic3r::ClipperLib::ctIntersection : kind == "union" ? Slic3r::ClipperLib::ctUnion :
        kind == "difference" ? Slic3r::ClipperLib::ctDifference : kind == "xor" ? Slic3r::ClipperLib::ctXor : throw std::invalid_argument("clip_type");
    Slic3r::ClipperLib::Clipper c;
    c.PreserveCollinear(r.value("preserve_collinear", false));
    c.StrictlySimple(r.value("strictly_simple", false));
    c.ReverseSolution(r.value("reverse_solution", false));
    if (r.contains("subject")) c.AddPaths(paths(r.at("subject")), Slic3r::ClipperLib::ptSubject, true);
    if (r.contains("open")) c.AddPaths(paths(r.at("open")), Slic3r::ClipperLib::ptSubject, false);
    if (r.contains("clip")) c.AddPaths(paths(r.at("clip")), Slic3r::ClipperLib::ptClip, true);
    if (r.value("tree", false) || r.contains("open")) {
        Slic3r::ClipperLib::PolyTree out;
        const bool ok = c.Execute(type, out, fill_type(r, "fill"), fill_type(r, r.contains("clip_fill") ? "clip_fill" : "fill"));
        return oracle::object({{"ok", oracle::boolean(ok)}, {"tree", tree(out)}});
    }
    Slic3r::ClipperLib::Paths out;
    const bool ok = c.Execute(type, out, fill_type(r, "fill"), fill_type(r, r.contains("clip_fill") ? "clip_fill" : "fill"));
    return oracle::object({{"ok", oracle::boolean(ok)}, {"paths", paths(out)}});
}

// Slic3r::ClipperLib::ClipperOffset as is.
std::string clipper_offset(const Json &r)
{
    Slic3r::ClipperLib::ClipperOffset c;
    if (r.contains("miter_limit")) c.MiterLimit = r.at("miter_limit");
    if (r.contains("arc_tolerance")) c.ArcTolerance = r.at("arc_tolerance");
    if (r.contains("shortest_edge")) c.ShortestEdgeLength = r.at("shortest_edge");
    c.AddPaths(paths(r.at("subject")), join(r, Slic3r::ClipperLib::jtMiter), end_type(r));
    Slic3r::ClipperLib::Paths out;
    c.Execute(out, r.at("delta").get<double>());
    return paths(out);
}

Flow flow(const Json &j)
{
    if (j.value("bridge", false))
        return Flow::bridging_flow(j.at("width").get<float>(), j.at("nozzle").get<float>());
    return Flow(j.at("width").get<float>(), j.at("height").get<float>(), j.at("nozzle").get<float>());
}

// Layer is a friend of the concentric fillers and hands them the configuration.
struct FloatingAccess : FillFloatingConcentric
{
    static void configure(FillFloatingConcentric &f, const PrintConfig *print, const PrintObjectConfig *object)
    {
        f.*&FloatingAccess::print_config        = print;
        f.*&FloatingAccess::print_object_config = object;
    }
};

// What Layer::make_fills() does for one expolygon.
std::string fill(const Json &r)
{
    std::unique_ptr<Fill> f(Fill::new_from_type(InfillPattern(r.at("pattern").get<int>())));
    BoundingBox bbox;
    for (const Json &p : r.at("bounding_box"))
        bbox.merge(point(p));
    f->set_bounding_box(bbox);
    f->layer_id        = r.at("layer_id");
    f->lock_region_id  = r.value("region", 0);
    f->z               = r.at("z");
    f->angle           = r.at("angle").get<float>();
    f->spacing         = r.at("spacing");
    f->link_max_length = r.value("link_max_length", coord_t(0));
    // make_fills() derives it from the nozzle.
    f->loop_clipping   = coord_t(scale_(r.at("flow").at("nozzle").get<float>()) * LOOP_CLIPPING_LENGTH_OVER_NOZZLE_DIAMETER);
    if (r.contains("no_overlap"))
        f->no_overlap_expolygons = expolygons(r.at("no_overlap"));
    FillParams params;
    params.density              = r.at("density").get<float>();
    params.multiline            = r.value("multiline", 1);
    params.pattern              = InfillPattern(r.at("pattern").get<int>());
    params.dont_adjust          = r.value("dont_adjust", false);
    params.anchor_length        = r.value("anchor_length", 1000.f);
    params.anchor_length_max    = r.value("anchor_length_max", 1000.f);
    params.resolution           = r.value("resolution", 0.0125);
    params.use_arachne          = params.pattern == ipConcentric || params.pattern == ipFloatingConcentric;
    params.layer_height         = r.at("layer_height");
    params.flow                 = flow(r.at("flow"));
    params.extrusion_role       = ExtrusionRole(r.at("role").get<int>());
    params.using_internal_flow  = r.value("using_internal_flow", false);
    params.no_extrusion_overlap = r.value("no_extrusion_overlap", 0.f);
    params.can_reverse          = r.value("can_reverse", !(params.pattern == ipGrid || params.pattern == ipFloatingConcentric));
    PrintConfig       print_config;
    PrintObjectConfig object_config;
    if (auto *floating = dynamic_cast<FillFloatingConcentric *>(f.get())) {
        object_config.detect_floating_vertical_shell.value = r.value("detect_floating", true);
        FloatingAccess::configure(*floating, &print_config, &object_config);
        floating->lower_layer_unsupport_areas = expolygons(r.at("lower_unsupported"));
        floating->lower_sparse_polys          = polygons(r.at("lower_sparse"));
    } else if (params.pattern == ipConcentric || params.pattern == ipLightning || params.pattern == ipAdaptiveCubic || params.pattern == ipSupportCubic)
        throw std::invalid_argument("this pattern needs the whole print");
    const Json &s = r.at("surface");
    Surface surface(SurfaceType(s.at("type").get<int>()), expolygon(s.at("expolygon")));
    surface.thickness        = s.value("thickness", -1.);
    surface.thickness_layers = s.value("thickness_layers", 1);
    surface.bridge_angle     = s.value("bridge_angle", -1.);
    ExtrusionEntitiesPtr out;
    f->fill_surface_extrusion(&surface, params, out);
    const std::string json = oracle::json(out);
    for (ExtrusionEntity *e : out)
        delete e;
    return json;
}

Algorithm::RegionExpansionParameters expansion(const Json &r)
{
    return Algorithm::RegionExpansionParameters::build(delta(r, "expansion"), delta(r, "step"), r.at("max_steps").get<size_t>());
}

#define WITH_REGION(name) [](const Json &r) { return std::visit([&](const auto &s) { return oracle::json(name(s, delta(r), join(r, DefaultJoinType), r.value("miter_limit", DefaultMiterLimit))); }, region(r.at("subject"))); }
#define WITH_CLIP(name) [](const Json &r) { return std::visit([&](const auto &s, const auto &c) { return oracle::json(name(s, c, safety(r))); }, region(r.at("subject")), region(r.at("clip"))); }

std::string intersection_any(const Json &r)
{
    const Region a = region(r.at("subject")), b = region(r.at("clip"));
    if (const auto *s = std::get_if<Polygons>(&a)) {
        if (const auto *c = std::get_if<Polygons>(&b))
            return oracle::json(intersection(*s, *c, safety(r)));
        throw std::invalid_argument("Studio has no intersection(Polygons, ExPolygons)");
    }
    return std::visit([&](const auto &c) { return oracle::json(intersection(std::get<ExPolygons>(a), c, safety(r))); }, b);
}

template<class Function> std::string lines_and_region(const Json &r, Function &&function)
{
    const Polylines subject = polylines(r.at("subject").at("polylines"));
    return std::visit([&](const auto &c) { return oracle::json(function(subject, c)); }, region(r.at("clip")));
}

const std::map<std::string, std::function<std::string(const Json &)>> operations = {
    {"clipper", clipper},
    {"clipper_offset", clipper_offset},
    {"clean_polygons", [](const Json &r) {
        Slic3r::ClipperLib::Paths in = paths(r.at("subject")), out;
        Slic3r::ClipperLib::CleanPolygons(in, out, r.value("distance", 1.415));
        return paths(out);
    }},
    {"offset", [](const Json &r) {
        const Json &s = r.at("subject");
        if (s.contains("polylines"))
            return oracle::json(offset(polylines(s.at("polylines")), delta(r), join(r, DefaultLineJoinType), r.value("miter_limit", DefaultLineMiterLimit),
                r.contains("end") ? end_type(r) : DefaultEndType));
        return std::visit([&](const auto &p) { return oracle::json(offset(p, delta(r), join(r, DefaultJoinType), r.value("miter_limit", DefaultMiterLimit))); }, region(s));
    }},
    {"offset_ex", WITH_REGION(offset_ex)},
    {"offset2_ex", [](const Json &r) {
        return oracle::json(offset2_ex(expolygons(r.at("subject").at("expolygons")), delta(r, "delta1"), delta(r, "delta2"), join(r, DefaultJoinType), r.value("miter_limit", DefaultMiterLimit)));
    }},
    {"opening", WITH_REGION(opening)},
    {"opening_ex", [](const Json &r) { return oracle::json(opening_ex(expolygons(r.at("subject").at("expolygons")), delta(r), join(r, DefaultJoinType), r.value("miter_limit", DefaultMiterLimit))); }},
    {"closing", [](const Json &r) { return oracle::json(closing(polygons(r.at("subject").at("polygons")), delta(r), join(r, DefaultJoinType), r.value("miter_limit", DefaultMiterLimit))); }},
    {"closing_ex", WITH_REGION(closing_ex)},
    {"union", [](const Json &r) {
        const Region s = region(r.at("subject"));
        if (r.contains("fill"))
            return oracle::json(union_(std::get<Polygons>(s), fill_type(r, "fill")));
        if (r.contains("with"))
            return oracle::json(union_(std::get<Polygons>(s), polygons(r.at("with").at("polygons"))));
        return std::visit([](const auto &p) { return oracle::json(union_(p)); }, s);
    }},
    {"union_ex", [](const Json &r) {
        const Region s = region(r.at("subject"));
        if (r.contains("fill"))
            return oracle::json(union_ex(std::get<Polygons>(s), fill_type(r, "fill")));
        if (r.contains("with")) {
            const Region w = region(r.at("with"));
            if (std::holds_alternative<Polygons>(w))
                return oracle::json(union_ex(std::get<ExPolygons>(s), std::get<Polygons>(w)));
            return oracle::json(union_ex(std::get<ExPolygons>(s), std::get<ExPolygons>(w), r.value("safety", false)));
        }
        return std::visit([](const auto &p) { return oracle::json(union_ex(p)); }, s);
    }},
    {"union_safety_offset_ex", [](const Json &r) { return std::visit([](const auto &p) { return oracle::json(union_safety_offset_ex(p)); }, region(r.at("subject"))); }},
    {"union_pt_chained_outside_in", [](const Json &r) { return oracle::json(union_pt_chained_outside_in(polygons(r.at("subject").at("polygons")))); }},
    {"diff", WITH_CLIP(diff)},
    {"diff_ex", WITH_CLIP(diff_ex)},
    {"intersection", intersection_any},
    {"intersection_ex", WITH_CLIP(intersection_ex)},
    {"xor_ex", [](const Json &r) { return oracle::json(xor_ex(expolygons(r.at("subject").at("expolygons")), expolygons(r.at("clip").at("expolygons")), safety(r))); }},
    {"diff_pl", [](const Json &r) { return lines_and_region(r, [](const auto &s, const auto &c) { return diff_pl(s, c); }); }},
    {"intersection_pl", [](const Json &r) { return lines_and_region(r, [](const auto &s, const auto &c) { return intersection_pl(s, c); }); }},
    {"simplify_polygons", [](const Json &r) { return oracle::json(simplify_polygons(polygons(r.at("subject").at("polygons")), r.value("preserve_collinear", false))); }},
    {"simplify_polygons_ex", [](const Json &r) { return oracle::json(simplify_polygons_ex(polygons(r.at("subject").at("polygons")), r.value("preserve_collinear", false))); }},
    {"top_level_islands", [](const Json &r) { return oracle::json(top_level_islands(polygons(r.at("subject").at("polygons")))); }},
    {"expolygon_simplify", [](const Json &r) {
        ExPolygons out;
        for (const ExPolygon &e : expolygons(r.at("subject").at("expolygons")))
            e.simplify(r.at("tolerance").get<double>(), &out);
        return oracle::json(out);
    }},
    {"douglas_peucker", [](const Json &r) { return oracle::json(MultiPoint::_douglas_peucker(points(r.at("points")), r.at("tolerance").get<double>())); }},
    {"polygon_douglas_peucker", [](const Json &r) {
        Polygons out = polygons(r.at("subject").at("polygons"));
        for (Polygon &p : out)
            p.douglas_peucker(r.at("tolerance").get<double>());
        return oracle::json(out);
    }},
    {"arc_fitting", [](const Json &r) {
        ExtrusionPath path(erNone, 0., 0.f, 0.f);
        path.polyline.points = points(r.at("points"));
        if (r.value("simplify", true))
            ArcFitter::do_arc_fitting_and_simplify(path.polyline.points, path.polyline.fitting_result, r.at("tolerance").get<double>());
        else
            ArcFitter::do_arc_fitting(path.polyline.points, path.polyline.fitting_result, r.at("tolerance").get<double>());
        return oracle::json(static_cast<const ExtrusionEntity &>(path));
    }},
    {"medial_axis", [](const Json &r) {
        std::vector<std::string> out;
        for (const ExPolygon &e : expolygons(r.at("subject").at("expolygons"))) {
            ThickPolylines lines;
            e.medial_axis(r.at("min_width").get<double>(), r.at("max_width").get<double>(), &lines);
            for (const ThickPolyline &l : lines) {
                std::vector<std::string> width;
                for (coordf_t w : l.width)
                    width.push_back(oracle::number(double(w)));
                out.push_back(oracle::object({{"points", oracle::json(l.points)}, {"width", oracle::array(width)},
                    {"endpoints", oracle::array({oracle::boolean(l.endpoints.first), oracle::boolean(l.endpoints.second)})}}));
            }
        }
        return oracle::array(out);
    }},
    {"elephant_foot", [](const Json &r) {
        return oracle::json(elephant_foot_compensation(expolygons(r.at("subject").at("expolygons")), flow(r.at("flow")), r.at("compensation").get<double>()));
    }},
    {"convex_hull", [](const Json &r) { return oracle::json(Geometry::convex_hull(points(r.at("points")))); }},
    {"chain_points", [](const Json &r) {
        Point start;
        if (r.contains("start"))
            start = point(r.at("start"));
        std::vector<std::string> out;
        for (size_t i : chain_points(points(r.at("points")), r.contains("start") ? &start : nullptr))
            out.push_back(oracle::number(i));
        return oracle::array(out);
    }},
    {"chain_polylines", [](const Json &r) {
        Point start;
        if (r.contains("start"))
            start = point(r.at("start"));
        return oracle::json(chain_polylines(polylines(r.at("polylines")), r.contains("start") ? &start : nullptr));
    }},
    {"bridge_direction", [](const Json &r) {
        const ExPolygons lower = expolygons(r.at("lower").at("expolygons"));
        BridgeDetector d(expolygons(r.at("subject").at("expolygons")), lower, r.at("spacing").get<coord_t>());
        const bool found = d.detect_angle(r.value("override", 0.));
        return oracle::object({{"found", oracle::boolean(found)}, {"angle", oracle::number(d.angle)},
            {"coverage", found ? oracle::json(d.coverage(-1, r.value("precise", false))) : "null"}, {"unsupported_edges", found ? oracle::json(d.unsupported_edges()) : "null"}});
    }},
    {"wave_seeds", [](const Json &r) {
        std::vector<std::string> out;
        for (const auto &s : Algorithm::wave_seeds(expolygons(r.at("subject").at("expolygons")), expolygons(r.at("boundary").at("expolygons")), delta(r, "tiny"), r.value("sorted", true)))
            out.push_back(oracle::object({{"src", oracle::number(s.src)}, {"boundary", oracle::number(s.boundary)}, {"path", oracle::json(s.path)}}));
        return oracle::array(out);
    }},
    {"expand_merge_expolygons", [](const Json &r) {
        return oracle::json(Algorithm::expand_merge_expolygons(expolygons(r.at("subject").at("expolygons")), expolygons(r.at("boundary").at("expolygons")), expansion(r)));
    }},
    {"propagate_waves", [](const Json &r) {
        std::vector<std::string> out;
        for (const auto &e : Algorithm::propagate_waves(expolygons(r.at("subject").at("expolygons")), expolygons(r.at("boundary").at("expolygons")), expansion(r)))
            out.push_back(oracle::object({{"src", oracle::number(e.src_id)}, {"boundary", oracle::number(e.boundary_id)}, {"polygon", oracle::json(e.polygon)}}));
        return oracle::array(out);
    }},
    {"area", [](const Json &r) {
        std::vector<std::string> out;
        for (const Polygon &p : polygons(r.at("subject").at("polygons")))
            out.push_back(oracle::number(p.area()));
        return oracle::array(out);
    }},
    {"centroid", [](const Json &r) {
        std::vector<std::string> out;
        for (const Polygon &p : polygons(r.at("subject").at("polygons")))
            out.push_back(oracle::json(p.centroid()));
        return oracle::array(out);
    }},
    {"contains", [](const Json &r) {
        const ExPolygons         subject = expolygons(r.at("subject").at("expolygons"));
        std::vector<std::string> out;
        for (const Point &p : points(r.at("points"))) {
            std::vector<std::string> row;
            for (const ExPolygon &e : subject)
                row.push_back(oracle::boolean(e.contains(p, r.value("border", true))));
            out.push_back(oracle::array(row));
        }
        return oracle::array(out);
    }},
    {"flow", [](const Json &r) { return oracle::json(flow(r)); }},
    {"fill", fill},
};

} // namespace

int main(int argc, char **)
{
    if (argc > 1) {
        std::cerr << "studio-kernel reads one JSON request per line: {\"op\":NAME,...}\noperations:";
        for (const auto &[name, function] : operations)
            std::cerr << ' ' << name;
        std::cerr << '\n';
        return 2;
    }
    // Boost.Log writes to the standard output, where the answers go.
    set_logging_level(0);
    std::string line;
    while (std::getline(std::cin, line)) {
        if (line.empty())
            continue;
        std::string id = "null";
        try {
            const Json request = Json::parse(line);
            if (request.contains("id"))
                id = request.at("id").dump();
            const auto found = operations.find(request.at("op").get<std::string>());
            if (found == operations.end())
                throw std::invalid_argument("unknown op");
            const std::string result = found->second(request);
            std::cout << "{\"id\":" << id << ",\"result\":" << result << "}\n" << std::flush;
        } catch (const std::exception &e) {
            std::cout << "{\"id\":" << id << ",\"error\":" << oracle::quote(e.what()) << "}\n" << std::flush;
        }
    }
    return 0;
}
