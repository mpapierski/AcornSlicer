//! Mesh-free Bambu sliced-plate parts. The executable stream remains
//! byte-identical to the independently replayed listing.
use mesh::PlateObject;
use pipeline::Result;
use profiles::{BedSurface, Job, Registry, Resolved};
use serde_json::json;
use slicer::Report;

pub(super) const GCODE: &str = "Metadata/plate_1.gcode";
pub(super) const CHECKSUM: &str = "Metadata/plate_1.gcode.md5";
pub(super) const PICK_ID: u32 = 1;

const TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
 <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
 <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
 <Default Extension="png" ContentType="image/png"/>
 <Default Extension="gcode" ContentType="text/x.gcode"/>
</Types>"#;
const ROOT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
 <Relationship Target="/Metadata/plate_1.png" Id="rel-2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail"/>
 <Relationship Target="/Metadata/plate_1.png" Id="rel-4" Type="http://schemas.bambulab.com/package/2021/cover-thumbnail-middle"/>
 <Relationship Target="/Metadata/plate_1_small.png" Id="rel-5" Type="http://schemas.bambulab.com/package/2021/cover-thumbnail-small"/>
</Relationships>"#;
const MODEL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:BambuStudio="http://schemas.bambulab.com/package/2021">
 <metadata name="Application">experimental_slicer</metadata>
 <metadata name="BambuStudio:3mfVersion">1</metadata>
 <metadata name="Title">Inspection only - do not print</metadata>
 <resources/>
 <build/>
</model>"#;
const PLATE_REL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Target="/Metadata/plate_1.gcode" Id="rel-1" Type="http://schemas.bambulab.com/package/2021/gcode"/>
</Relationships>"#;
const PLATE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
 <plate>
  <metadata key="plater_id" value="1"/>
  <metadata key="plater_name" value="Inspection only - do not print"/>
  <metadata key="locked" value="false"/>
  <metadata key="filament_map_mode" value="Auto For Flush"/>
  <metadata key="filament_maps" value="1"/>
  <metadata key="filament_volume_maps" value="0"/>
  <metadata key="gcode_file" value="Metadata/plate_1.gcode"/>
  <metadata key="thumbnail_file" value="Metadata/plate_1.png"/>
  <metadata key="thumbnail_no_light_file" value="Metadata/plate_no_light_1.png"/>
  <metadata key="top_file" value="Metadata/top_1.png"/>
  <metadata key="pick_file" value="Metadata/pick_1.png"/>
 </plate>
</config>"#;
const CUT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<objects><object id="1"><cut_id id="0" check_sum="1" connectors_cnt="0"/></object></objects>"#;
const SEQUENCE: &str = r#"{"plate_1":{"nozzle_sequence":[0],"optimal_assignment":[0],"sequence":[1]}}"#;

#[derive(Hash)]
pub(super) struct Parts(pub Vec<(&'static str, String)>);

fn xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub(super) fn contact<'a>(
    report: &'a Report,
    object: &PlateObject,
    bed_um: [u32; 2],
) -> Result<&'a slicer::Contact> {
    let layout = report.plate_layout().ok_or("Missing plate layout")?;
    check_contact(layout, object.id, bed_um)
}

pub(super) fn check_contact(
    layout: &slicer::PlateLayout,
    id: mesh::ObjectId,
    bed_um: [u32; 2],
) -> Result<&slicer::Contact> {
    let [contact] = layout.contacts.as_slice() else {
        return Err("Expected one bed contact".into());
    };
    if contact.id != id
        || !layout.missing.is_empty()
        || contact.min.iter().any(|&v| v < 0)
        || contact.max.iter().zip(bed_um).any(|(&v, b)| v > i64::from(b))
    {
        return Err("Object placement and bed contact disagree".into());
    }
    Ok(contact)
}

pub(super) fn parts(
    registry: &Registry,
    job: &Job,
    resolved: &Resolved,
    object: &PlateObject,
    report: &Report,
    color: [u8; 3],
) -> Result<Parts> {
    let printer = &registry.printers[&job.printer];
    let machine = &printer.data.machine;
    let tool = &printer.data.tools[0];
    let filament = &registry.materials[&job.materials[0]].data;
    let id = filament.filament_id.as_deref().ok_or("Missing tray identifier")?;
    let density = filament
        .density_g_cm3
        .as_ref()
        .ok_or("Missing filament density")?
        .value;
    let model = machine.model_id.as_deref().ok_or("Missing machine identifier")?;
    let tags = report.x1c_viewer_tags().ok_or("Missing layer metadata")?;
    let contact = contact(report, object, machine.bed_um)?;
    let name = &object.name;
    if name.trim().is_empty()
        || name.len() > 255
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
    {
        return Err("Invalid plate object name".into());
    }
    let [r, g, b] = color;
    let color = format!("#{r:02X}{g:02X}{b:02X}");
    let o = &resolved.options;
    let p = &o.planning;
    let t = p.job.thermal;
    let mm = |v: u32| f64::from(v) / 1000.;
    let nozzle = mm(tool.nozzle_um);
    let bounds = [contact.min[0], contact.min[1], contact.max[0], contact.max[1]].map(|v| v as f64 / 1000.);
    let first = report
        .layer_times
        .first()
        .ok_or("Missing first layer")?
        .duration_ms as f64
        / 1000.;
    let footprint = json!({
        "bbox_all":bounds,
        "bbox_objects":[{"area":contact.twice_area as f64 / 2e6,"bbox":bounds,
            "id":PICK_ID,"layer_height":o.slice.first_layer_height,"name":name}],
        "bed_type":"textured_plate","filament_colors":[color],"filament_ids":[0],
        "first_extruder":0,"first_layer_time":first,"is_seq_print":false,
        "nozzle_diameter":nozzle,"version":2,
    });
    let xy = |p: &[i64; 2]| format!("{}x{}", p[0] as f64 / 1000., p[1] as f64 / 1000.);
    let mut project = json!({
        "name":"project_settings","from":"project","version":printer.meta.version.as_ref(),
        "printer_model":machine.model,"printer_settings_id":job.printer.name.as_ref(),
        "printer_variant":nozzle.to_string(),"printer_technology":"FFF","printer_structure":"corexy",
        "extruder_offset":[xy(&tool.offset_um)],
        "printable_area":machine.printable.iter().map(xy).collect::<Vec<_>>(),
        "bed_exclude_area":machine.excluded.iter().flatten().map(xy).collect::<Vec<_>>(),
        "printable_height":mm(machine.motion.build_height_um).to_string(),
        "curr_bed_type":BedSurface::TexturedPei.label(),"gcode_flavor":"marlin","use_relative_e_distances":"1",
        "nozzle_diameter":[nozzle.to_string()],"nozzle_volume_type":["Standard"],
        "print_settings_id":job.process.name.as_ref(),"print_sequence":"by layer",
        "filament_settings_id":[job.materials[0].name.as_ref()],"filament_ids":[id],
        "filament_map":["1"],"filament_colour":[color],"filament_type":[filament.kind],
        "filament_vendor":[filament.vendor.as_ref().ok_or("Missing filament vendor")?],
        "filament_density":[density.to_string()],
        "filament_diameter":[(f64::from(p.machine.extrusion.filament_diameter_nm) / 1e6).to_string()],
        "filament_flow_ratio":[(f64::from(p.machine.extrusion.multiplier_bp) / 10_000.).to_string()],
        "filament_max_volumetric_speed":[p.machine.speed.max_flow_mm3_s().to_string()],
        "nozzle_temperature":[t.nozzle_c.to_string()],
        "nozzle_temperature_initial_layer":[t.first_nozzle_c.to_string()],
        "textured_plate_temp":[t.bed_c.to_string()],"textured_plate_temp_initial_layer":[t.first_bed_c.to_string()],
    });
    match p.loop_direction {
        slicer::LoopDirection::Clockwise => project["print_in_clockwise"] = json!("1"),
        slicer::LoopDirection::CounterClockwise => project["print_in_clockwise"] = json!("0"),
        slicer::LoopDirection::Source => {}
    }
    let auxiliary = p.job.auxiliary_fan.ok_or("Missing auxiliary fan setting")?;
    let lift = match p.hop.strategy {
        slicer::HopStrategy::Auto => "Auto Lift",
        slicer::HopStrategy::Spiral => "Spiral Lift",
        slicer::HopStrategy::Slope => "Slope Lift",
        slicer::HopStrategy::Normal => "Normal Lift",
    };
    let (pattern, degrees) = crate::printed_infill(&report.plan);
    let process = json!({
        "auxiliary_fan":"1","additional_cooling_fan_speed":[auxiliary.percent.to_string()],
        "close_additional_fan_first_x_layers":[auxiliary.off_layers.to_string()],
        "additional_fan_full_speed_layer":["0"],
        "layer_height":o.slice.layer_height.to_string(),"initial_layer_print_height":o.slice.first_layer_height.to_string(),
        "line_width":mm(p.widths.base_um).to_string(),
        "seam_position":match p.seam {
            slicer::Seam::Aligned => "aligned",
            slicer::Seam::Rear => "back",
            slicer::Seam::Nearest => "nearest",
            slicer::Seam::Random => "random",
            slicer::Seam::Front => "front",
        },
        "seam_placement_away_from_overhangs":if p.seam_placement_away_from_overhangs {"1"} else {"0"},
        "seam_gap":format!("{}%", 100. * f64::from(p.seam_gap_um) / f64::from(tool.nozzle_um)),
        "wall_generator":"classic",
        "slice_closing_radius":mm(p.slice_closing_radius_um).to_string(),
        "top_surface_pattern":"monotonicline",
        "bottom_surface_pattern":"monotonic",
        "sub_top_surface_pattern":"monotonic",
        "minimum_sparse_infill_area": (p.surfaces.unwrap_or_default().minimum_sparse_area_milli_mm2 as f64/1000.).to_string(),
        "top_one_wall_type":p.classic.unwrap_or_default().top_one_wall.as_str(),
        "top_area_threshold":format!("{}%",p.classic.unwrap_or_default().top_area_threshold_percent),
        "only_one_wall_first_layer":if p.classic.is_some_and(|s|s.only_one_wall_first_layer) {"1"} else {"0"},
        "gap_infill_speed":p.machine.speed.gap_mm_s.to_string(),
        "filter_out_gap_fill":mm(p.classic.unwrap_or_default().filter_out_gap_fill_um).to_string(),
        "detect_thin_wall":if p.classic.is_some_and(|s|s.detect_thin_wall) {"1"} else {"0"},
        "detect_overhang_wall":if p.classic.is_some_and(|s|s.detect_overhang_wall) {"1"} else {"0"},
        "wall_loops":o.strength.walls.to_string(),"top_shell_layers":o.strength.top_layers.to_string(),
        "bottom_shell_layers":o.strength.bottom_layers.to_string(),
        "sparse_infill_density":format!("{}%",o.strength.density.percent()),"sparse_infill_pattern":pattern,"infill_direction":degrees.to_string(),
        "ensure_vertical_shell_thickness":p.vertical_shell.as_str(),
        "detect_floating_vertical_shell":if p.detect_floating_vertical_shell {"1"} else {"0"},
        "detect_narrow_internal_solid_infill":if p.detect_narrow_internal_solid_infill {"1"} else {"0"},
        "vertical_shell_speed":[p.machine.speed.vertical_shell.to_string()],
        "small_perimeter_speed":[p.machine.speed.small_loop.to_string()],
        "small_perimeter_threshold":[mm(p.machine.speed.small_loop_um).to_string()],
        "top_shell_thickness":mm(p.top_shell_thickness_um).to_string(),
        "bottom_shell_thickness":mm(p.bottom_shell_thickness_um).to_string(),
        "enable_support":"0","enable_arc_fitting":if tags.arcs > 0 {"1"} else {"0"},
    });
    let motion = json!({
        "reduce_infill_retraction_mode":"Auto",
        "retract_when_changing_layer":[if p.machine.retraction.on_layer_change {"1"} else {"0"}],
        "retraction_minimum_travel":[mm(p.machine.retraction.min_travel_um).to_string()],
        "retraction_length":[mm(p.machine.retraction.distance_um).to_string()],
        "retraction_speed":[p.machine.retraction.speed_mm_s.to_string()],
        "deretraction_speed":[p.machine.retraction.deretract_speed().to_string()],
        "wipe":[if p.wipe.enabled {"1"} else {"0"}],
        "wipe_distance":[mm(p.wipe.distance_um).to_string()],
        "retract_before_wipe":[format!("{}%",p.wipe.before_percent)],
        "z_hop":[mm(p.hop.height_um).to_string()],"z_hop_types":[lift],
        "retract_lift_above":[mm(p.hop.above_um).to_string()],
        "retract_lift_below":[mm(p.hop.below_um.ok_or("Missing lift limit")?).to_string()],
        "enable_overhang_speed":[if p.machine.speed.overhang_wall_mm_s.is_some() {"1"} else {"0"}],
        "overhang_1_4_speed":[p.machine.speed.overhang_bands_mm_s[0].to_string()],
        "overhang_2_4_speed":[p.machine.speed.overhang_bands_mm_s[1].to_string()],
        "overhang_3_4_speed":[p.machine.speed.overhang_bands_mm_s[2].to_string()],
        "overhang_4_4_speed":[p.machine.speed.overhang_bands_mm_s[3].to_string()],
        "overhang_totally_speed":[p.machine.speed.overhang_wall_mm_s.unwrap_or_default().to_string()],
        "bridge_speed":[p.machine.speed.bridge_mm_s.to_string()],
    });
    for mut settings in [process, motion] {
        project.as_object_mut().unwrap().append(settings.as_object_mut().unwrap());
    }
    let estimate = &report.run.value;
    let seconds = match estimate.seconds() {
        // PartPlateList::store_to_3mf_structure() cuts its float.
        seconds if report.x1c_time().is_some() => seconds as f32 as u64,
        seconds => seconds.ceil() as u64,
    };
    let grams = estimate.volume_mm3 * density / 1000.;
    let metres = estimate.filament_mm / 1000.;
    let name = xml(name);
    let last = tags.layers.checked_sub(1).ok_or("No printable layers")?;
    let version = env!("CARGO_PKG_VERSION");
    let info = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
 <header>
  <header_item key="X-BBL-Client-Type" value="slicer"/>
  <header_item key="X-BBL-Client-Version" value="{version}"/>
 </header>
 <plate>
  <metadata key="index" value="1"/>
  <metadata key="extruder_type" value="0"/>
  <metadata key="nozzle_volume_type" value="0"/>
  <metadata key="printer_model_id" value="{model}"/>
  <metadata key="nozzle_diameters" value="{nozzle}"/>
  <metadata key="timelapse_type" value="0"/>
  <metadata key="prediction" value="{seconds}"/>
  <metadata key="weight" value="{grams:.2}"/>
  <metadata key="pause_count" value="0"/>
  <metadata key="first_layer_time" value="{first:.6}"/>
  <metadata key="outside" value="false"/>
  <metadata key="support_used" value="false"/>
  <metadata key="label_object_enabled" value="false"/>
  <metadata key="support_material_on_wipe_tower" value="false"/>
  <metadata key="enable_filament_dynamic_map" value="false"/>
  <metadata key="has_filament_switcher" value="false"/>
  <metadata key="multi_nozzle_diameter_mode" value="0"/>
  <metadata key="filament_maps" value="1"/>
  <metadata key="limit_filament_maps" value="0"/>
  <object identify_id="{PICK_ID}" name="{name}" skipped="false"/>
  <filament id="1" tray_info_idx="{id}" type="PLA" color="{color}" used_m="{metres:.2}" used_g="{grams:.2}" group_id="0" nozzle_diameter="{nozzle:.2}" volume_type="Standard" used_for_object="true" used_for_support="false" directly_used="true"/>
  <nozzle id="0" extruder_id="1" nozzle_diameter="{nozzle}" volume_type="Standard"/>
  <layer_filament_lists><layer_filament_list filament_list="0" layer_ranges="0 {last}"/></layer_filament_lists>
 </plate>
</config>"#
    );
    Ok(Parts(vec![
        ("[Content_Types].xml", TYPES.into()),
        ("_rels/.rels", ROOT.into()),
        ("3D/3dmodel.model", MODEL.into()),
        ("Metadata/plate_1.json", footprint.to_string()),
        ("Metadata/project_settings.config", project.to_string()),
        ("Metadata/_rels/model_settings.config.rels", PLATE_REL.into()),
        ("Metadata/model_settings.config", PLATE.into()),
        ("Metadata/cut_information.xml", CUT.into()),
        ("Metadata/slice_info.config", info),
        ("Metadata/filament_sequence.json", SEQUENCE.into()),
    ]))
}
