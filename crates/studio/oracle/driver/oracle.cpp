// SPDX-License-Identifier: AGPL-3.0-or-later
// Headless slicer around the pinned Studio sources. Follows the path CLI::run
// (src/BambuStudio.cpp) takes for
//   --load-settings ... --load-filaments ... --arrange 1 --orient 0 --slice 0
//   [--allow-rotations=0] model.stl [model.stl ...]
// with STLs, one filament and a Bambu Lab printer. Line numbers below refer
// to that file at v02.09.02.62. The plate geometry comes from
// src/slic3r/GUI/PartPlate.cpp, which cannot be built without wxWidgets.
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <string>
#include <vector>

#include <boost/algorithm/string.hpp>
#include <boost/filesystem.hpp>
#include <tbb/task_arena.h>

#include "libslic3r/Arrange.hpp"
#include "libslic3r/BuildVolume.hpp"
#include "libslic3r/GCode/GCodeProcessor.hpp"
#include "libslic3r/Log.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/ModelArrange.hpp"
#include "libslic3r/Platform.hpp"
#include "libslic3r/Print.hpp"
#include "libslic3r/PrintConfig.hpp"
#include "libslic3r/Utils.hpp"

#include "dump.hpp"
#include "schedule.hpp"

using namespace Slic3r;
using namespace Slic3r::arrangement;

namespace {

// Studio's PartPlate GROUND_Z.
constexpr float GROUND_Z = -0.03f;

struct Options
{
    std::vector<std::string> models;
    std::string config;
    std::string gcode;
    std::string dump;
    std::string resources = "/Applications/BambuStudio.app/Contents/Resources";
    std::string steps;
    std::string layers;
    bool        rotations = false;
    unsigned    threads   = 0;
    unsigned    log       = 1;
    std::vector<Vec2d> offsets;
};

[[noreturn]] void usage(const char *problem)
{
    if (problem)
        std::cerr << "studio-oracle: " << problem << "\n\n";
    std::cerr <<
        "studio-oracle --config LISTING_OR_CONFIG --gcode OUT MODEL.stl [MODEL.stl ...] [options]\n"
        "  --config FILE      Studio listing; its CONFIG_BLOCK is the configuration\n"
        "  --gcode FILE       write Studio's G-code here\n"
        "  --dump FILE        write intermediates as JSON lines\n"
        "  --steps a,b,...    dump only these steps (see README.md)\n"
        "  --layers 1-20      dump only these layers, counted from 0\n"
        "  --allow-rotations 0|1  Studio's flag of the same name, default 0\n"
        "  --offset X,Y       place the object here instead of arranging it; one for each\n"
        "                     model, in their order\n"
        "  --threads N        limit TBB's parallelism\n"
        "  --schedule SEED    studio-defined only: slice the triangles in an order that threads\n"
        "                     could have taken; 0 or absent is the order of the mesh\n"
        "  --flip-loops 136:0,...  studio-defined only: LAYER:LOOP of the floating_loops whose\n"
        "                     self_intersect came out the other way (see README.md)\n"
        "  --resources DIR    Studio's Resources directory\n"
        "  --log N            Studio's log level, 0 fatal .. 5 trace\n";
    std::exit(2);
}

Options parse(int argc, char **argv)
{
    Options o;
    auto    value = [&](int &i) -> std::string {
        if (i + 1 >= argc)
            usage((std::string("missing value for ") + argv[i]).c_str());
        return argv[++i];
    };
    for (int i = 1; i < argc; ++i) {
        const std::string a = argv[i];
        if (a == "--config") o.config = value(i);
        else if (a == "--gcode") o.gcode = value(i);
        else if (a == "--dump") o.dump = value(i);
        else if (a == "--steps") o.steps = value(i);
        else if (a == "--layers") o.layers = value(i);
        else if (a == "--allow-rotations") o.rotations = value(i) != "0";
        else if (a == "--resources") o.resources = value(i);
        else if (a == "--threads") o.threads = unsigned(std::stoul(value(i)));
        else if (a == "--schedule") oracle::set_schedule(unsigned(std::stoul(value(i))));
        else if (a == "--flip-loops") oracle::set_flips(value(i));
        else if (a == "--log") o.log = unsigned(std::stoul(value(i)));
        else if (a == "--offset") {
            const std::string v = value(i);
            Vec2d             offset;
            if (std::sscanf(v.c_str(), "%lf,%lf", &offset.x(), &offset.y()) != 2)
                usage("--offset wants X,Y");
            o.offsets.push_back(offset);
        } else if (a.rfind("--", 0) == 0)
            usage(("unknown option " + a).c_str());
        else o.models.push_back(a);
    }
    if (o.models.empty() || o.config.empty())
        usage("a model and --config are required");
    if (!o.offsets.empty() && o.offsets.size() != o.models.size())
        usage("--offset is for every model or for none");
    return o;
}

// PartPlate::calc_bounding_boxes and PartPlateList::preprocess_exclude_areas,
// for the single plate at the origin.
void add_exclude_areas(ArrangePolygons &regions, const DynamicPrintConfig &config, float inflation)
{
    const Pointfs             &area = config.option<ConfigOptionPoints>("bed_exclude_area")->values;
    std::vector<BoundingBoxf3> boxes;
    BoundingBoxf3              box;
    for (size_t i = 0; i < area.size(); ++i) {
        if (i % 4 == 0)
            box = BoundingBoxf3();
        box.merge(Vec3d(area[i].x(), area[i].y(), 0.0));
        if (i % 4 == 3) {
            box.max(2) = double(int(config.opt_float("printable_height")));
            box.min(2) = GROUND_Z;
            boxes.emplace_back(box);
        }
    }
    for (size_t i = 0; i < boxes.size(); ++i) {
        Polygon ap({{scaled(boxes[i].min.x()), scaled(boxes[i].min.y())},
                    {scaled(boxes[i].max.x()), scaled(boxes[i].min.y())},
                    {scaled(boxes[i].max.x()), scaled(boxes[i].max.y())},
                    {scaled(boxes[i].min.x()), scaled(boxes[i].max.y())}});
        ArrangePolygon ret;
        ret.poly.contour   = ap;
        ret.translation    = Vec2crd(0, 0);
        ret.rotation       = 0.0f;
        ret.is_virt_object = true;
        ret.bed_idx        = 0;
        ret.height         = 1;
        ret.name           = "ExcludedRegion" + std::to_string(i);
        ret.inflation      = inflation;
        regions.emplace_back(std::move(ret));
    }
}

// CLI::run 6472-6866, duplicate_count == 0 and plate_to_slice == 0.
void arrange_model(Model &model, const DynamicPrintConfig &config, bool allow_rotations)
{
    ArrangePolygons selected, unselected, unprintable;
    ArrangeParams   cfg;
    for (ModelObject *mo : model.objects)
        for (ModelInstance *mi : mo->instances) {
            ArrangePolygon ap = get_instance_arrange_poly(mi, config);
            ap.itemid         = int(selected.size());
            selected.emplace_back(ap);
        }
    if (config.has("print_sequence"))
        cfg.is_seq_print = config.option<ConfigOptionEnum<PrintSequence>>("print_sequence")->value == PrintSequence::ByObject;
    // MAX_PLATE_COUNT virtual objects in Studio; the arranger only opens plate 0 here.
    add_exclude_areas(unselected, config, 0.f);

    cfg.allow_rotations                     = allow_rotations;
    cfg.allow_multi_materials_on_same_plate = true;
    cfg.avoid_extrusion_cali_region         = false;
    cfg.clearance_height_to_rod             = config.opt_float("extruder_clearance_height_to_rod");
    cfg.clearance_height_to_lid             = config.opt_float("extruder_clearance_height_to_lid");
    cfg.cleareance_radius                   = config.opt_float("extruder_clearance_max_radius");
    cfg.printable_height                    = config.opt_float("printable_height");
    cfg.min_obj_distance                    = 0;
    if (cfg.is_seq_print) {
        cfg.bed_shrink_x = BED_SHRINK_SEQ_PRINT;
        cfg.bed_shrink_y = BED_SHRINK_SEQ_PRINT;
    }
    if (auto s = config.option<ConfigOptionEnum<PrinterStructure>>("printer_structure"))
        cfg.align_to_y_axis = s->value == PrinterStructure::psI3;

    update_arrange_params(cfg, config, selected);
    update_selected_items_inflation(selected, config, cfg);
    update_unselected_items_inflation(unselected, config, cfg);
    Points beds = get_shrink_bedpts(config, cfg);
    add_exclude_areas(cfg.excluded_regions, config, scale_(1));
    cfg.progressind = [](unsigned, std::string = "") {};

    arrange(selected, unselected, beds, cfg);
    arrange(unprintable, {}, beds, cfg);
    for (ArrangePolygon &ap : selected) {
        if (ap.bed_idx != 0)
            throw Slic3r::RuntimeError("the arranger put the object on plate " + std::to_string(ap.bed_idx));
        ap.apply();
    }
}

void on_status(const PrintBase::SlicingStatus &status)
{
    if (status.warning_step != -1)
        std::cerr << "studio warning: " << status.text << "\n";
}

int run(const Options &o)
{
    set_logging_level(o.log);
    detect_platform();
    set_resources_dir(o.resources);
    set_var_dir(o.resources + "/images");
    set_local_dir(o.resources + "/i18n");
    set_sys_shapes_dir(o.resources + "/shapes");
    set_temporary_dir(boost::filesystem::temp_directory_path().string());

    if (!o.dump.empty()) {
        std::vector<std::string> steps;
        if (!o.steps.empty())
            boost::split(steps, o.steps, boost::is_any_of(","));
        int first = 0, last = std::numeric_limits<int>::max();
        if (!o.layers.empty()) {
            const int read = std::sscanf(o.layers.c_str(), "%d-%d", &first, &last);
            if (read < 1)
                usage("--layers wants FIRST-LAST");
            if (read == 1)
                last = first;
        }
        oracle::configure(o.dump, steps, first, last);
    }

    // The listing records every key of the configuration Print::apply() saw.
    DynamicPrintConfig config;
    {
        ConfigSubstitutions subst = config.load_from_gcode_file(o.config, ForwardCompatibilitySubstitutionRule::Enable);
        for (const ConfigSubstitution &s : subst)
            std::cerr << "config substitution: " << s.opt_def->opt_key << " = " << s.old_value << "\n";
        if (!subst.empty())
            throw Slic3r::RuntimeError("the configuration block does not load exactly");
    }

    // The X1C profile leaves this vector empty, which GCode::append_full_config()
    // takes for nil and omits. The default would be {0}.
    if (!config.has("extruder_printable_height"))
        config.option<ConfigOptionFloatsNullable>("extruder_printable_height", true)->values.clear();

    // 2107-2440. The labels of objects are the ids of their instances, which come from one
    // counter for all that a Model owns, so that the order of these steps shows in a listing.
    std::vector<Model> models;
    for (const std::string &file : o.models) {
        Model                     model;
        DynamicPrintConfig        ignored;
        ConfigSubstitutionContext context(ForwardCompatibilitySubstitutionRule::Enable);
        model = Model::read_from_file(file, &ignored, &context, LoadStrategy::LoadModel | LoadStrategy::AddDefaultInstances);
        if (model.objects.size() != 1)
            throw Slic3r::RuntimeError(file + " has not one object");
        for (ModelObject *mo : model.objects)
            mo->ensure_on_bed();
        models.push_back(std::move(model));
    }
    // 4613-4630
    if (models.size() > 1) {
        Model m;
        for (Model &model : models)
            for (ModelObject *mo : model.objects)
                m.add_object(*mo);
        m.add_default_instances();
        models.clear();
        models.emplace_back(std::move(m));
    }
    Model &model = models[0];

    // 4767-4800
    config.normalize_fdm();
    config.option<ConfigOptionEnum<PrinterTechnology>>("printer_technology", true)->value = ptFFF;
    {
        FullPrintConfig full;
        full.apply(config, true);
        config.apply(full, true);
    }
    for (const auto &[key, problem] : config.validate(true))
        throw Slic3r::RuntimeError("config " + key + ": " + problem);

    const int filament_count = int(config.option<ConfigOptionStrings>("filament_type")->values.size());
    if (filament_count != 1)
        throw Slic3r::RuntimeError("the oracle reproduces single-filament jobs only");

    // 5120-5180: PartPlateList creates the plate's Print before arranging.
    const Vec3d plate_origin(0., 0., 0.);
    Print       print;
    print.set_plate_origin(plate_origin);
    print.set_plate_index(0);

    // 6266
    Model::setExtruderParams(config, filament_count);
    if (o.offsets.empty())
        arrange_model(model, config, o.rotations);
    for (size_t i = 0; i < o.offsets.size(); ++i) {
        ModelObject *mo = model.objects[i];
        for (ModelInstance *mi : mo->instances) {
            mi->set_offset(X, o.offsets[i].x());
            mi->set_offset(Y, o.offsets[i].y());
        }
        mo->invalidate_bounding_box();
    }

    // 7330-7550
    model.curr_plate_index = 0;
    const BuildVolume volume(config.option<ConfigOptionPoints>("printable_area")->values,
                             config.opt_float("printable_height"), {}, {});
    if (model.update_print_volume_state(volume) == 0)
        throw Slic3r::RuntimeError("nothing inside the print volume");
    for (ModelObject *mo : model.objects)
        for (ModelInstance *mi : mo->instances) {
            mi->use_loaded_id_for_label = true;
            if (mi->print_volume_state != ModelInstancePVS_Inside)
                throw Slic3r::RuntimeError("the object is not inside the print volume");
            const Vec3d off = mi->get_offset();
            std::fprintf(stderr, "placement %s instance %zu %.17g %.17g %.17g\n", mo->name.c_str(), mi->get_labeled_id(), off.x(), off.y(), off.z());
        }

    // 7889-8010; the plate has no settings of its own.
    DynamicPrintConfig applied = config;
    if (!applied.has("nozzle_volume_type"))
        applied.option<ConfigOptionEnumsGeneric>("nozzle_volume_type", true)->values.resize(1, nvtStandard);
    applied.option<ConfigOptionInts>("filament_map", true)->values.assign(filament_count, 1);
    applied.option<ConfigOptionInts>("filament_volume_map", true)
        ->values.assign(filament_count, applied.option<ConfigOptionEnumsGeneric>("nozzle_volume_type")->values[0]);

    // 8012-8160
    print.apply(model, applied);
    print.set_no_check_flag(false);
    std::vector<StringObjectException> warnings;
    if (auto err = print.validate(&warnings); !err.string.empty())
        throw Slic3r::RuntimeError("validate: " + err.string);
    for (const auto &w : warnings)
        std::cerr << "studio validate warning: " << w.string << "\n";
    print.set_status_callback(on_status);
    const std::string printer_model = applied.opt_string("printer_model", true);
    print.set_BBL_Printer(printer_model.compare(0, 9, "Bambu Lab") == 0);
    Model::setExtruderParams(config, filament_count);
    Model::setPrintSpeedTable(config, print.config());
    std::unordered_map<std::string, long long> times;
    print.process(&times);
    if (const std::string conflict = print.get_conflict_string(); !conflict.empty())
        throw Slic3r::RuntimeError("conflict: " + conflict);

    if (!o.gcode.empty()) {
        GCodeProcessorResult result;
        print.export_gcode(boost::filesystem::absolute(o.gcode).string(), &result, nullptr);
        if (result.gcode_check_result.error_code)
            std::cerr << "gcode check error " << result.gcode_check_result.error_code << "\n";
    }
    oracle::close();
    if (!oracle::schedule_used())
        throw std::runtime_error("--schedule needs studio-defined");
    if (oracle::flips_left())
        throw std::runtime_error("--flip-loops names loops that did not occur, or needs studio-defined");
    return 0;
}

} // namespace

int main(int argc, char **argv)
{
    const Options o = parse(argc, argv);
    try {
        if (o.threads) {
            // Thread.cpp:223 waits for as many workers as the arena admits, so the
            // limit has to be the arena's.
            int code = 1;
            tbb::task_arena(int(o.threads)).execute([&] { code = run(o); });
            return code;
        }
        return run(o);
    } catch (const std::exception &e) {
        std::cerr << "studio-oracle: " << e.what() << "\n";
        return 1;
    }
}
