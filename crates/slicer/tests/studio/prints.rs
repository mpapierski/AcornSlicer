// SPDX-License-Identifier: AGPL-3.0-only
//! Prints with Bambu Studio's algorithms, for tests inside and outside of the crate.
use mesh::{Plate, PlaneSide, SliceSettings};
use slicer::procedures::{FirmwarePolicy, Procedure, Procedures};
use slicer::{
    ClassicSettings, Density, InfillConnections, OwnSpeed, Plan, Planning, Routing, Seam, Slicer,
    Speed, Strength, VerticalShell,
};

pub fn planning() -> Planning {
    let mut p = Planning {
        slice_closing_radius_um: 49,
        section_xy: slicer::SectionXY::Centered,
        bead_shape: slicer::BeadShape::Rounded,
        classic: Some(ClassicSettings::default()),
        surfaces: Some(Default::default()),
        vertical_shell: VerticalShell::Enabled,
        detect_floating_vertical_shell: true,
        seam: Seam::Aligned,
        seam_placement_away_from_overhangs: false,
        routing: Routing::Studio,
        ..Planning::default()
    };
    p.wall_resolution.max_deviation_um = 12;
    p.bridges.enabled = true;
    p.bridges.thick_external = false;
    p
}

pub fn strength(density: u8) -> Strength {
    Strength {
        density: Density::new(density).unwrap(),
        infill_connections: InfillConnections::Studio,
        ..Strength::default()
    }
}

/// The settings of the X1 Carbon's 0.20 mm Standard profile with Bambu PLA Basic.
pub fn x1_carbon() -> Planning {
    let mut p = planning();
    p.plane_side = PlaneSide::Below;
    p.section_z = slicer::SectionZ::Centered;
    p.classic = Some(ClassicSettings { top_one_wall: slicer::TopOneWall::All, ..Default::default() });
    p.surfaces = Some(slicer::SurfaceSettings {
        minimum_sparse_area_milli_mm2: 15_000,
        top_pattern: slicer::TopPattern::MonotonicLines,
        monotonic_bottom: true,
        monotonic_sub_top: true,
    });
    p.detect_narrow_internal_solid_infill = true;
    p.top_shell_thickness_um = 1000;
    p.reduce_infill_retraction = true;
    p.widths = slicer::LineWidths {
        base_um: 420,
        first_um: Some(500),
        first_fill_um: Some(500),
        outer_um: 420,
        inner_um: 450,
        solid_um: 420,
        top_um: 420,
        sparse_um: 450,
        inner_unset: false,
    };
    p.infill_overlap_percent = 15;
    p.brim = slicer::BrimSettings {
        auto: true,
        gap_um: 100,
        adhesion_permille: 1000,
        support_mm_s: Speed::new(150),
    };
    p.elephant_foot_um = 150;
    p.seam_gap_um = 60;
    p.hop.height_um = 400;
    p.hop.strategy = slicer::HopStrategy::Auto;
    p.hop.below_um = Some(249_000);
    p.wipe.enabled = true;
    p.acceleration = slicer::AccelerationSettings {
        default: 10_000,
        first: 500,
        outer: 5000,
        inner: 0,
        top: 2000,
        sparse: 10_000,
        travel: 10_000,
        first_travel: 6000,
        short_travel: 250,
    };
    p.machine.extrusion.multiplier_bp = 9800;
    p.machine.retraction = slicer::RetractionSettings {
        distance_um: 800,
        min_travel_um: 1000,
        on_layer_change: true,
        speed_mm_s: 30,
        deretract_mm_s: None,
    };
    p.machine.speed = slicer::SpeedSettings {
        vertical_shell: slicer::SpeedOrPercent::percent(80),
        wall_mm_s: Speed::new(200),
        inner_wall_mm_s: OwnSpeed::At(Speed::new(300)),
        small_loop: slicer::SpeedOrPercent::percent(50),
        small_loop_um: 0,
        first_layer_mm_s: Some(Speed::new(50)),
        first_fill_mm_s: Some(Speed::new(105)),
        infill_mm_s: Speed::new(270),
        gap_mm_s: Speed::new(250),
        skin_mm_s: Speed::new(250),
        top_mm_s: OwnSpeed::At(Speed::new(200)),
        bridge_mm_s: Speed::new(50),
        overhang_bands_mm_s: [0, 50, 30, 10].map(Speed::new),
        overhang_wall_mm_s: Some(Speed::new(10)),
        travel_mm_s: Speed::new(500),
        max_flow_milli: 21_000,
        smooth_coefficient_milli: 150_000,
    };
    p.job.slowdown = slicer::SlowdownSettings {
        enabled: true,
        at_floor: slicer::CoolingAtFloor::Continue,
        min_layer_ms: 4000,
        min_print_mm_s: Some(Speed::new(20)),
    };
    p.job.firmware.tool_offset_um = [0, 2000];
    p.job.firmware.scan_first_layer = true;
    let axes = slicer::AxisLimits {
        velocity_mm_s: [500, 500, 20],
        acceleration_mm_s2: [20_000, 20_000, 500],
    };
    p.profile.axes = axes;
    p.profile.controller = Some(slicer::ControllerLimits {
        axes,
        e_velocity_mm_s: 30,
        e_acceleration_mm_s2: 5000,
        print_mm_s2: 20_000,
        retract_mm_s2: 5000,
        jerk_hundredths: [900, 900, 300, 250],
    });
    p
}

/// Those of the same profile.
pub fn standard() -> Strength {
    Strength { walls: 2, top_layers: 5, bottom_layers: 3, ..strength(15) }
}

/// With the X1 Carbon's bed.
pub fn plan_for_x1_carbon(
    engine: &Slicer,
    plate: &Plate,
    strength: Strength,
    layer_height: f32,
    planning: Planning,
) -> Plan {
    engine.plan_in_area(
        plate,
        SliceSettings { layer_height, first_layer_height: 0.2 },
        strength,
        &Default::default(),
        planning,
        slicer::PrintArea {
            excluded: vec![vec![[0, 0], [18_000, 0], [18_000, 28_000], [0, 28_000]]],
            ..Default::default()
        },
    )
}

pub fn plate_with(name: &str, stl: &[u8]) -> Plate {
    let mut plate = Plate::new([256.; 2]);
    plate.excluded = vec![[0., 0.], [18., 0.], [18., 28.], [0., 28.]];
    plate.add(name, mesh::parse_stl(stl).unwrap()).unwrap();
    plate
}

/// A slab on two piers, with walls over air, bridges between the piers and others over its infill.
pub fn table() -> mesh::Mesh {
    table_of(2., 5.)
}

/// The same with other heights of the piers and the whole.
pub fn table_of(piers: f32, top: f32) -> mesh::Mesh {
    let mut table = mesh::Mesh::cuboid([0.; 3], [5., 12., piers]);
    for (low, high) in [([15., 0., 0.], [20., 12., piers]), ([0., 0., piers], [20., 12., top])] {
        let part = mesh::Mesh::cuboid(low, high);
        table.positions.extend(part.positions);
        table.normals.extend(part.normals);
    }
    table
}

/// Two parts that skip some heights, around one that ends below them. The way from part to part
/// turns around where it ends.
pub fn plate_with_several() -> Plate {
    plate_at([[60., 120.], [60.3, 60.], [110., 90.25]])
}

/// The same parts so far from each other that they can be printed one after another. The second is
/// lower than the first.
pub fn plate_for_one_by_one() -> Plate {
    plate_at([[60., 60.], [170.3, 60.25], [60., 170.]])
}

fn plate_at(places: [[f64; 2]; 3]) -> Plate {
    let mut plate = plate_with("sparse", include_bytes!("sparse.stl"));
    for (name, stl) in [("shelf", &include_bytes!("shelf.stl")[..]), ("sparse", include_bytes!("sparse.stl"))] {
        plate.add(name, mesh::parse_stl(stl).unwrap()).unwrap();
    }
    let ids: Vec<_> = plate.objects().iter().map(|object| object.id).collect();
    for (id, place) in ids.into_iter().zip(places) {
        plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&place);
    }
    plate
}

/// The same plate with a post so thin that it gets a brim.
pub fn plate_with_post() -> Plate {
    let mut plate = plate_with_several();
    let id = plate.add("post", mesh::Mesh::cuboid([0.; 3], [3., 3., 10.])).unwrap();
    plate.get_mut(id).unwrap().offset[..2].copy_from_slice(&[170., 170.]);
    plate
}

/// A block with a side that leans out, where the walls are overhangs and slow down gradually.
pub fn leaning() -> Plate {
    let mut mesh = mesh::Mesh::cuboid([0.; 3], [16., 16., 3.]);
    mesh.positions.iter_mut().filter(|p| p[0] > 0. && p[2] > 0.).for_each(|p| p[0] += 3.5);
    let mut plate = Plate::new([256.; 2]);
    plate.add("leaning", mesh).unwrap();
    plate
}

/// The same with a part whose narrow solid infill lies partly on sparse infill, along two slopes.
pub fn sloped() -> Plate {
    let mut mesh = mesh::Mesh::cuboid([0.; 3], [22., 24., 3.]);
    let above = mesh.positions.iter_mut().filter(|p| p[2] > 0.);
    above.for_each(|p| p[0] += if p[0] > 0. { -6. } else { 6. });
    let mut plate = leaning();
    let id = plate.add("sloped", mesh).unwrap();
    plate.get_mut(id).unwrap().offset[1] += 50.;
    plate
}

/// Short templates around the layers.
pub fn templates(time_lapse: bool) -> Procedures {
    let hooks = [
        (
            "machine_start_gcode",
            "; {total_layer_count} layers up to {max_print_z} mm\n\
             M140 S55\nG28\nM190 S55\n\
             G29 A X{first_layer_print_min[0]} Y{first_layer_print_min[1]} \
             I{first_layer_print_size[0]} J{first_layer_print_size[1]}\n\
             M109 S220\nG90\nM83\nG1 X18 Y3 Z0.8 F18000\nG1 Z0.2\nG1 X60 E4 F3000",
        ),
        ("filament_start_gcode", "; filament start\nM106 P3 S150"),
        ("layer_change_gcode", "; layer {layer_num+1} of [total_layer_count]\nM73 L{layer_num+1}"),
        ("time_lapse_gcode", "; picture at {layer_z} below {max_layer_z} mm"),
        ("filament_end_gcode", "; filament end"),
        (
            "machine_end_gcode",
            "M400\nG92 E0\nG1 E-0.8 F1800\nG1 Z{max_layer_z + 0.5} F900\nG1 X65 Y245 F12000\n\
             M140 S0\nM106 S0\nM104 S0\nM400\nM18 X Y Z",
        ),
    ];
    Procedures {
        policy: FirmwarePolicy::X1Carbon { time_lapse },
        hooks: hooks.map(|(name, source)| Procedure::new(name, "Test", source)).into(),
        ..Default::default()
    }
}

/// The settings of the X1 Carbon with all that these templates need.
pub fn x1_carbon_job() -> Planning {
    let mut planning = x1_carbon();
    let job = &mut planning.job;
    job.thermal = slicer::ThermalSettings { first_nozzle_c: 220, nozzle_c: 220, first_bed_c: 55, bed_c: 55 };
    job.fan = slicer::FanSettings {
        first_layers: 1,
        first_percent: 0,
        min_percent: 100,
        max_percent: 100,
        threshold_ms: 100_000,
        overhang: Some(slicer::OverhangFan { degree: Some(3), percent: 100, lead_ms: 0 }),
        ..Default::default()
    };
    job.auxiliary_fan =
        Some(slicer::AuxiliaryFanSettings { off_layers: 1, percent: 70, ..Default::default() });
    job.firmware.auxiliary_fan_p2 = true;
    planning
}

/// With these templates.
pub fn plan_with_templates(
    engine: &Slicer,
    plate: &Plate,
    strength: Strength,
    time_lapse: bool,
    edit: impl FnOnce(&mut Planning),
) -> Plan {
    let mut planning = x1_carbon_job();
    edit(&mut planning);
    plan_for_x1_carbon(engine, plate, strength, 0.2, planning).with_procedures(templates(time_lapse))
}

/// With layers of 0.2 mm, and without what the X1 Carbon needs.
#[allow(dead_code)]
pub fn slice(engine: &Slicer, plate: &Plate, strength: Strength, planning: Planning) -> slicer::Report {
    let plan = engine.plan_with(plate, SliceSettings::default(), strength, &Default::default(), planning);
    engine.slice(plan, &std::sync::atomic::AtomicBool::new(false)).unwrap()
}

/// The names of the stages that ran.
#[allow(dead_code)]
pub fn ran(r: &slicer::Report) -> std::collections::BTreeSet<&'static str> {
    let ran = r.run.events.values().filter(|event| event.action == slicer::Action::Computed);
    ran.map(|event| event.node.name).collect()
}
