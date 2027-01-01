use super::*;
use slicer::{MachineSettings, Planning, PrintArea, SpeedSettings, Switch};

/// Store explicit edits separately so they survive a profile switch even if
/// an intermediate preset happens to have the same value.
#[derive(Clone, Debug, Default)]
pub struct JobOverrides {
    fields: BTreeMap<OptionKey, f32>,
    pub sequence: Option<slicer::Sequence>,
    pub vertical_shell: Option<slicer::VerticalShell>,
    pub detect_narrow_internal_solid_infill: Option<bool>,
    pub detect_floating_vertical_shell: Option<bool>,
    pub reduce_infill_retraction: Option<bool>,
    pub retract_on_layer_change: Option<bool>,
    pub hop_strategy: Option<slicer::HopStrategy>,
    pub wipe: Option<bool>,
    pub dialect: Option<slicer::Dialect>,
    /// Write the printer's time-lapse hook, as Studio always does. The printer skips it unless
    /// it records the print. On by default.
    pub time_lapse: Option<bool>,
    pub bed_surface: Option<BedSurface>,
}
impl JobOverrides {
    /// Whether the job has a value of its own. Some settings are only in presets.
    pub fn has(&self, switch: Switch) -> bool {
        match switch {
            Switch::PrintSequence => self.sequence.is_some(),
            Switch::VerticalShells => self.vertical_shell.is_some(),
            Switch::NarrowFill => self.detect_narrow_internal_solid_infill.is_some(),
            Switch::FloatingShells => self.detect_floating_vertical_shell.is_some(),
            Switch::InfillRetraction => self.reduce_infill_retraction.is_some(),
            Switch::LayerRetraction => self.retract_on_layer_change.is_some(),
            Switch::LiftStrategy => self.hop_strategy.is_some(),
            Switch::Wipe => self.wipe.is_some(),
            Switch::TimeLapse => self.time_lapse.is_some(),
            Switch::ArcFitting | Switch::LoopDirection | Switch::SmoothSpeeds | Switch::FirstLayerScan
            | Switch::OverhangFan | Switch::FullFanLayer | Switch::SlowLayerFan => false,
        }
    }
    pub fn capture(&mut self, field: OptionKey, options: &PrintOptions) {
        self.fields.insert(field, field.get(options));
    }
    pub fn contains(&self, field: OptionKey) -> bool {
        self.fields.contains_key(&field)
    }
    pub fn reset(&mut self, field: OptionKey) {
        self.fields.remove(&field);
    }
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
            && self.sequence.is_none()
            && self.vertical_shell.is_none()
            && self.detect_narrow_internal_solid_infill.is_none()
            && self.detect_floating_vertical_shell.is_none()
            && self.reduce_infill_retraction.is_none()
            && self.retract_on_layer_change.is_none()
            && self.hop_strategy.is_none()
            && self.wipe.is_none()
            && self.dialect.is_none()
            && self.time_lapse.is_none()
            && self.bed_surface.is_none()
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub printer: Id,
    pub active_tool: usize,
    pub materials: Vec<Id>,
    pub process: Id,
    pub overrides: JobOverrides,
}

#[derive(Clone, Debug)]
pub struct Resolved {
    pub procedures: slicer::procedures::Procedures,
    pub bed_surface: Option<BedSurface>,
    pub inherited: PrintOptions,
    pub options: PrintOptions,
    pub area: PrintArea,
    pub origins: BTreeMap<OptionKey, Arc<str>>,
    /// Where the settings without a number are from.
    pub switch_origins: BTreeMap<Switch, Arc<str>>,
    pub warnings: Vec<String>,
}

impl MaterialProfile {
    pub(crate) fn bed_temperature(&self, surface: Option<BedSurface>, first: bool) -> Option<u32> {
        if let Some(surface) = surface {
            let targets = self.surfaces.get(&surface)?;
            return Some(if first {
                targets.first.value
            } else {
                targets.regular.value
            });
        }
        if first {
            self.first_bed_c.or(self.bed_c)
        } else {
            self.bed_c.or(self.first_bed_c)
        }
    }
}

fn compatible(id: &Id, meta: &Metadata, printer: &Id) -> bool {
    id.vendor == printer.vendor
        && (meta.compatible_printers.is_empty() || meta.compatible_printers.contains(printer))
}

fn choose<T>(
    presets: &BTreeMap<Id, Preset<T>>,
    printer: &Id,
    previous: Option<&Id>,
    default: Option<&Id>,
) -> Result<Id, String> {
    let fits = |id: &Id| presets.get(id).is_some_and(|p| compatible(id, &p.meta, printer));
    if let Some(old) = previous {
        if fits(old) {
            return Ok(old.clone());
        }
        if let Some(id) = presets
            .keys()
            .find(|id| id.vendor == printer.vendor && id.family() == old.family() && fits(id))
        {
            return Ok(id.clone());
        }
    }
    default
        .filter(|id| fits(id))
        .or_else(|| presets.keys().find(|id| fits(id)))
        .cloned()
        .ok_or_else(|| format!("No compatible preset for {}", printer.name))
}

impl Resolved {
    /// Apply XY dimensions, excluded areas and what else the arranger has to know, without
    /// changing any object transform.
    pub fn update_plate(&self, plate: &mut mesh::Plate) {
        plate.bed_size = self.options.bed_size;
        let corners = self.area.excluded.iter().flatten();
        plate.excluded = corners.map(|p| p.map(|um| um as f64 / 1000.)).collect();
        let planning = &self.options.planning;
        plate.clearance = (planning.sequence == slicer::Sequence::ByObject)
            .then(|| (f64::from(planning.profile.clearance.radius_um) / 1000.) as f32);
    }
    pub fn placement_warnings(&self, plate: &mesh::Plate) -> usize {
        let um = |mm: f32| (mm as f64 * 1000.).round() as i64;
        let [w, d] = self.options.bed_size.map(um);
        let limits = [w, d, i64::from(self.options.planning.profile.build_height_um)];
        plate
            .objects()
            .iter()
            .filter(|o| o.visible)
            .filter(|o| {
                let bounds = o.world_bounds();
                let low = bounds.min.map(um);
                let high = bounds.max.map(um);
                (0..3).any(|i| low[i] < 0 || high[i] > limits[i]) || !self.area.footprint_fits(low, high)
            })
            .count()
    }
}

impl Registry {
    pub fn processes_for<'a>(&'a self, printer: &'a Id) -> impl Iterator<Item = &'a Id> {
        self.processes
            .iter()
            .filter(move |(id, p)| compatible(id, &p.meta, printer))
            .map(|(id, _)| id)
    }
    pub fn materials_for<'a>(&'a self, printer: &'a Id) -> impl Iterator<Item = &'a Id> {
        self.materials
            .iter()
            .filter(move |(id, p)| compatible(id, &p.meta, printer))
            .map(|(id, _)| id)
    }

    /// Keep a compatible choice, then try the same family for the new
    /// printer, then the vendor default. Never move or mutate a plate.
    pub fn job_for(&self, printer: &Id, previous: Option<&Job>) -> Result<Job, String> {
        let config = &self.printers.get(printer).ok_or("Unknown printer")?.data;
        let same_model = previous.is_some_and(|j| {
            j.printer.vendor == printer.vendor
                && self
                    .printers
                    .get(&j.printer)
                    .is_some_and(|p| p.data.machine.model == config.machine.model)
        });
        let active_tool = previous
            .filter(|j| same_model && j.active_tool < config.tools.len())
            .map_or(config.default_tool, |j| j.active_tool);
        let process = choose(
            &self.processes,
            printer,
            previous.map(|j| &j.process),
            config.default_process.as_ref(),
        )?;
        let materials = (0..config.tools.len())
            .map(|i| {
                choose(
                    &self.materials,
                    printer,
                    previous.and_then(|j| {
                        // The selected filament follows the active tool across
                        // models even when the new machine has fewer heads.
                        let index = if !same_model && i == active_tool {
                            j.active_tool
                        } else {
                            i
                        };
                        j.materials.get(index).or(j.materials.get(j.active_tool))
                    }),
                    config
                        .default_materials
                        .get(i)
                        .or(config.default_materials.first()),
                )
            })
            .collect::<Result<_, _>>()?;
        Ok(Job {
            printer: printer.clone(),
            active_tool,
            materials,
            process,
            overrides: previous.map(|j| j.overrides.clone()).unwrap_or_default(),
        })
    }

    pub fn resolve(&self, job: &Job) -> Result<Resolved, String> {
        let printer = self.printers.get(&job.printer).ok_or("Unknown printer")?;
        let config = &printer.data;
        let machine = &config.machine;
        let tool = config.tools.get(job.active_tool).ok_or("Unknown active tool")?;
        if job.materials.len() != config.tools.len() {
            return Err("Assign one material to each tool".into());
        }
        let material = &job.materials[job.active_tool];
        let mat = self.materials.get(material).ok_or("Unknown filament")?;
        let process = self.processes.get(&job.process).ok_or("Unknown process")?;
        let mut warnings = Vec::new();
        for (id, meta) in [(material, &mat.meta), (&job.process, &process.meta)] {
            if !compatible(id, meta, &job.printer) {
                warnings.push(format!("{} is incompatible with {}", id.name, job.printer.name));
            }
        }
        let m = &mat.data;
        if !m.compatible_processes.is_empty() && !m.compatible_processes.contains(&job.process) {
            warnings.push(format!("{} does not support this process", material.name));
        }
        if tool
            .excluded_materials
            .iter()
            .any(|kind| kind.eq_ignore_ascii_case(&m.kind))
        {
            warnings.push(format!("Tool {} excludes {}", job.active_tool + 1, m.kind));
        }
        let p = &process.data;
        let v = p.tool_speeds.get(&job.active_tool).unwrap_or(&p.speeds);
        let overhang = m.overhang_override.unwrap_or(v.overhang);
        let declared = [&mat.meta, &process.meta, &printer.meta]
            .into_iter()
            .find_map(|meta| meta.template_fields.get("curr_bed_type"));
        let bed_surface = if m.surfaces.is_empty() {
            None
        } else if let Some(surface) = job.overrides.bed_surface {
            Some(surface)
        } else if let Some((gcode_template::Value::String(label), _)) = declared {
            BedSurface::ALL.into_iter().find(|s| s.label() == label.as_ref())
        } else {
            [BedSurface::TexturedPei, BedSurface::HighTemp]
                .into_iter()
                .find(|surface| m.surfaces.contains_key(surface))
        };
        if let Some(surface) = bed_surface
            && !m.surfaces.contains_key(&surface)
        {
            warnings.push(format!(
                "No {} temperatures for {}. Select another plate.",
                surface.label(),
                material.family()
            ));
        }
        let mut retraction = tool.retraction;
        if let Some(enabled) = m.retract_on_layer_change {
            retraction.on_layer_change = enabled;
        }
        if let Some(d) = m.retract_distance_um {
            retraction.distance_um = d;
        }
        if let Some(s) = m.retract_speed_mm_s {
            retraction.speed_mm_s = s;
        }
        if let Some(s) = m.deretract_speed_mm_s {
            retraction.deretract_mm_s = Some(s).filter(|&s| s != 0);
        }
        if let Some(t) = m.retract_min_travel_um {
            retraction.min_travel_um = t;
        }
        let mut settings = slicer::JobSettings::default();
        settings.thermal.nozzle_c = m.nozzle_c.or(m.first_nozzle_c).unwrap_or(0);
        settings.thermal.first_nozzle_c = m.first_nozzle_c.unwrap_or(settings.thermal.nozzle_c);
        settings.thermal.bed_c = m.bed_temperature(bed_surface, false).unwrap_or(0);
        settings.thermal.first_bed_c = m.bed_temperature(bed_surface, true).unwrap_or(0);
        settings.fan = slicer::FanSettings {
            first_layers: m.first_fan_layers.unwrap_or(1),
            first_percent: m.first_fan_percent.unwrap_or(0),
            min_percent: m.fan_min_percent.unwrap_or(0),
            max_percent: m.fan_max_percent.unwrap_or(100),
            threshold_ms: m.fan_threshold_ms.unwrap_or(0),
            keeps_running: m.fan_keeps_running,
            full_layer: m.full_fan_layer.unwrap_or(0),
            overhang: m.overhang_fan,
        };
        let x1c = job.single_x1c(config);
        settings.slowdown = slicer::SlowdownSettings {
            enabled: m.slow_short_layers,
            min_layer_ms: m.min_layer_ms.unwrap_or(0),
            min_print_mm_s: m.min_print_mm_s,
        };
        // No preset has this. Studio writes the procedure for the pictures into every listing, and we
        // have procedures only for this printer.
        settings.time_lapse = x1c;
        let fw = &config.firmware;
        let auxiliary_fan_p2 = x1c && fw.auxiliary_fan == Some(true);
        if auxiliary_fan_p2 {
            settings.auxiliary_fan = m.auxiliary_fan;
        }
        let filters =
            fw.air_filtration == Some(true) && m.air_filtration.as_ref().is_some_and(|flag| flag.value);
        settings.firmware = slicer::Firmware {
            dialect: match fw.dialect.to_ascii_lowercase().as_str() {
                "marlin" | "marlin2" | "marlin_legacy" => slicer::Dialect::Marlin,
                "klipper" => slicer::Dialect::Klipper,
                _ => slicer::Dialect::Unsupported,
            },
            heated_bed: fw.heated_bed.unwrap_or(true),
            part_fan: fw.part_fan.unwrap_or(true),
            origin_um: machine.origin_um,
            auxiliary_fan_p2,
            scan_first_layer: x1c && fw.scan_first_layer == Some(true),
            // Studio's default is 60.
            exhaust_percent: (x1c && filters)
                .then(|| m.exhaust_percent.as_ref().map_or(60, |v| v.value.into())),
            tool_offset_um: if x1c && job.overrides.dialect.is_none() {
                tool.offset_um
            } else {
                [0; 2]
            },
            relative_e: fw.relative_e.unwrap_or(true),
        };
        let seam_gap_um = p.seam_gap.resolve_um(tool.nozzle_um)?;
        if let SeamGap::NozzlePercent(percent) = p.seam_gap
            && !job.overrides.contains(OptionKey::SeamGap)
            && (f64::from(tool.nozzle_um) * percent / 100. - f64::from(seam_gap_um)).abs() > 1e-6
        {
            let gap = f64::from(seam_gap_um) / 1000.;
            warnings.push(format!("Rounded seam_gap · {percent}% of the nozzle to {gap} mm"));
        }
        let (f, t) = (m.transfers, tool.transfers);
        let hop = slicer::HopSettings {
            height_um: f.hop_um.or(t.hop_um).unwrap_or_default(),
            strategy: f.strategy.or(t.strategy).unwrap_or_default(),
            above_um: f.above_um.or(t.above_um).unwrap_or_default(),
            below_um: f.below_um.or(t.below_um),
        };
        let wipe = slicer::WipeSettings {
            enabled: f.wipe.or(t.wipe).unwrap_or(false),
            distance_um: f
                .wipe_um
                .or(t.wipe_um)
                .unwrap_or(slicer::WipeSettings::default().distance_um),
            before_percent: f.before_percent.or(t.before_percent).unwrap_or_default(),
        };
        let inherited = PrintOptions {
            slice: p.slice,
            strength: p.strength,
            bed_size: machine.bed_um.map(|v| v as f32 / 1000.),
            planning: Planning {
                hop,
                wipe,
                job: settings,
                acceleration: v.acceleration,
                profile: machine.motion,
                widths: p.widths,
                min_layer_um: tool.layer_range_um[0],
                slice_closing_radius_um: p.slice_closing_radius_um,
                vertical_shell: p.vertical_shell,
                classic: p.classic,
                surfaces: p.surfaces,
                detect_narrow_internal_solid_infill: p.detect_narrow_internal_solid_infill,
                detect_floating_vertical_shell: p.detect_floating_vertical_shell,
                top_shell_thickness_um: p.top_shell_thickness_um,
                bottom_shell_thickness_um: p.bottom_shell_thickness_um,
                reduce_infill_retraction: match p.infill_retraction {
                    InfillRetraction::Disabled => false,
                    InfillRetraction::Enabled => true,
                    InfillRetraction::Auto => m.allow_auto_reduction,
                },
                bridges: slicer::BridgeSettings {
                    nozzle_um: tool.nozzle_um,
                    ..p.bridges
                },
                elephant_foot_um: p.elephant_foot_um,
                brim: slicer::BrimSettings {
                    // `getadhesionCoeff()`
                    adhesion_permille: match mat.data.kind.as_str() {
                        "PETG" | "PCTG" => 2000,
                        "TPU" | "TPU-AMS" => 500,
                        _ => 1000,
                    },
                    ..p.brim
                },
                infill_overlap_percent: p.infill_overlap_percent,
                wall_resolution: p.wall_resolution,
                curves: p.curves,
                seam: p.seam,
                sequence: p.sequence,
                loop_direction: p.loop_direction,
                seam_placement_away_from_overhangs: p.seam_placement_away_from_overhangs,
                seam_gap_um,
                raft_gap_nm: p.raft_gap_nm,
                machine: MachineSettings {
                    speed: SpeedSettings {
                        wall_mm_s: v.wall_mm_s,
                        inner_wall_mm_s: v.inner_wall_mm_s,
                        small_loop: v.small_loop,
                        small_loop_um: v.small_loop_um,
                        first_layer_mm_s: v.first_layer_mm_s,
                        first_fill_mm_s: v.first_fill_mm_s,
                        infill_mm_s: v.infill_mm_s,
                        gap_mm_s: v.gap_mm_s,
                        skin_mm_s: v.skin_mm_s,
                        top_mm_s: v.top_mm_s,
                        smooth_coefficient_milli: v.smooth_coefficient_milli,
                        vertical_shell: v.vertical_shell,
                        bridge_mm_s: overhang.bridge_mm_s,
                        overhang_wall_mm_s: overhang.unsupported_mm_s,
                        overhang_bands_mm_s: overhang.bands_mm_s,
                        travel_mm_s: v.travel_mm_s,
                        max_flow_milli: m
                            .max_flow_milli
                            .unwrap_or(SpeedSettings::default().max_flow_milli),
                    },
                    retraction,
                    extrusion: m.extrusion,
                },
            },
        };
        let mut origins = BTreeMap::new();
        let mut options = inherited;
        for key in OptionKey::ALL {
            use OptionKey::*;
            let (id, meta) = match key {
                FirstNozzle | Nozzle | FirstBed | Bed | FirstFanLayers | FirstFan | FanMin | FanMax
                | AuxiliaryFan | AuxiliaryOffLayers | FanThreshold | SlowShortLayers | MinLayerTime
                | MinPrintSpeed | Diameter | Multiplier | MaxFlow => (material, &mat.meta),
                RetractDistance if m.retract_distance_um.is_some() => (material, &mat.meta),
                RetractSpeed if m.retract_speed_mm_s.is_some() => (material, &mat.meta),
                DeretractSpeed if m.deretract_speed_mm_s.is_some() => (material, &mat.meta),
                HopHeight if f.hop_um.is_some() => (material, &mat.meta),
                HopAbove if f.above_um.is_some() => (material, &mat.meta),
                HopBelow if f.below_um.is_some() => (material, &mat.meta),
                WipeDistance if f.wipe_um.is_some() => (material, &mat.meta),
                BeforeWipe if f.before_percent.is_some() => (material, &mat.meta),
                MinTravel if m.retract_min_travel_um.is_some() => (material, &mat.meta),
                BridgeSpeed
                | OverhangWallSpeed
                | OverhangQuarter
                | OverhangHalf
                | OverhangThreeQuarters
                | OverhangFull
                    if m.overhang_override.is_some() =>
                {
                    (material, &mat.meta)
                }
                BridgeFlow
                | BridgeAngle
                | ThickBridges
                | BridgeSpeed
                | OverhangWallSpeed
                | OverhangQuarter
                | OverhangHalf
                | OverhangThreeQuarters
                | OverhangFull
                | ElephantFoot
                | AutoBrim
                | BrimGap
                | InfillOverlap
                | OptionKey::SeamGap
                | WallSeam
                | SeamsAvoidOverhangs
                | SliceClosingRadius
                | WallResolution
                | LineWidth
                | FirstWidth
                | InnerWidth
                | OuterWidth
                | SparseWidth
                | SolidWidth
                | TopWidth
                | FirstFillWidth
                | LayerHeight
                | FirstLayerHeight
                | Walls
                | TopLayers
                | BottomLayers
                | Infill
                | SparsePattern
                | InfillDirection
                | WallSpeed
                | InnerWallSpeed
                | SmallLoopSpeed
                | SmallLoopRadius
                | FirstLayerSpeed
                | FirstFillSpeed
                | VerticalShellSpeed
                | SkinSpeed
                | TopSpeed
                | InfillSpeed
                | GapSpeed
                | GapFilter
                | ThinWalls
                | OverhangWalls
                | SingleTopWall
                | TopAreaThreshold
                | MinimumSparseArea
                | MonotonicBottom
                | MonotonicSubTop
                | MonotonicTop
                | SingleFirstWall
                | TravelSpeed
                | DefaultAccel
                | FirstAccel
                | OuterAccel
                | InnerAccel
                | TopAccel
                | SparseAccel
                | TravelAccel
                | FirstTravelAccel
                | ShortTravelAccel
                | SupportSpeed
                | RaftGap => (&job.process, &process.meta),
                _ => (&job.printer, &printer.meta),
            };
            let origin = if let Some(value) = job.overrides.fields.get(&key) {
                key.set(&mut options, *value);
                Arc::from("Job override")
            } else if matches!(key, StartupPrime | ParkLift) {
                Arc::from("Generic lifecycle")
            } else if matches!(key, FirstBed | Bed)
                && let Some(s) = bed_surface
            {
                match m.surfaces.get(&s) {
                    Some(targets) if key == FirstBed => targets.first.origin.clone(),
                    Some(targets) => targets.regular.origin.clone(),
                    None => "Missing plate target".into(),
                }
            } else {
                meta.origins.get(&key).unwrap_or(&id.name).clone()
            };
            origins.insert(key, origin);
        }
        let of_switch = |switch| {
            use Switch::*;
            if job.overrides.has(switch) {
                return Arc::from("Job override");
            }
            let of_printer = (&job.printer, &printer.meta);
            let of_process = (&job.process, &process.meta);
            let of_material = (material, &mat.meta);
            let of_filament = |own: bool| if own { of_material } else { of_printer };
            let (id, meta) = match switch {
                VerticalShells | FloatingShells | NarrowFill | PrintSequence | ArcFitting | LoopDirection
                | SmoothSpeeds => of_process,
                // The process can leave it to the filament.
                InfillRetraction if p.infill_retraction == crate::InfillRetraction::Auto => of_material,
                InfillRetraction => of_process,
                LayerRetraction => of_filament(m.retract_on_layer_change.is_some()),
                LiftStrategy => of_filament(f.strategy.is_some()),
                Wipe => of_filament(f.wipe.is_some()),
                FirstLayerScan => of_printer,
                OverhangFan | FullFanLayer | SlowLayerFan => of_material,
                TimeLapse => return Arc::from("Slicer default"),
            };
            meta.switch_origins.get(&switch).unwrap_or(&id.name).clone()
        };
        let switch_origins = Switch::ALL.into_iter().map(|switch| (switch, of_switch(switch))).collect();
        if let Some(pct) = v.sparse_percent
            && !job.overrides.contains(OptionKey::SparseAccel)
        {
            let a = &mut options.planning.acceleration;
            let own = v.default_acceleration.as_ref().filter(|_| !job.overrides.contains(OptionKey::DefaultAccel));
            let default = own.map_or(f64::from(a.default), |own| own.value);
            a.sparse = (default * pct / 100.).round() as u32;
        }
        if let Some(v) = job.overrides.hop_strategy {
            options.planning.hop.strategy = v;
        }
        if let Some(v) = job.overrides.wipe {
            options.planning.wipe.enabled = v;
        }
        if let Some(enabled) = job.overrides.reduce_infill_retraction {
            options.planning.reduce_infill_retraction = enabled;
        }
        if let Some(enabled) = job.overrides.retract_on_layer_change {
            options.planning.machine.retraction.on_layer_change = enabled;
        }
        if let Some(enabled) = job.overrides.detect_narrow_internal_solid_infill {
            options.planning.detect_narrow_internal_solid_infill = enabled;
        }
        if let Some(enabled) = job.overrides.detect_floating_vertical_shell {
            options.planning.detect_floating_vertical_shell = enabled;
        }
        if let Some(enabled) = job.overrides.vertical_shell {
            options.planning.vertical_shell = enabled;
        }
        if let Some(sequence) = job.overrides.sequence {
            options.planning.sequence = sequence;
        }
        if let Some(enabled) = job.overrides.time_lapse {
            options.planning.job.time_lapse = enabled;
        }
        if let Some(dialect) = job.overrides.dialect {
            options.planning.job.firmware.dialect = dialect;
        }
        let selected = options.planning.job;
        if selected.firmware.dialect == slicer::Dialect::Unsupported {
            warnings.push(format!("Unsupported dialect · {}", fw.dialect));
        }
        if selected.thermal.first_nozzle_c == 0 || selected.thermal.nozzle_c == 0 {
            warnings.push("Missing nozzle temperature · set the target in Job.".into());
        }
        if selected.fan.min_percent > selected.fan.max_percent {
            warnings.push("Fan minimum exceeds maximum. Using the maximum as the limit.".into());
        }
        let [min, max] = tool.layer_range_um;
        for (label, h) in [
            ("Initial layer", options.slice.first_layer_height),
            ("Layer", options.slice.layer_height),
        ] {
            let um = (h * 1000.).round() as u32;
            if um < min || um > max || um > tool.nozzle_um {
                warnings.push(format!(
                    "{label} height {h} mm outside tool range {:.2}–{:.2} mm",
                    min as f32 / 1000.,
                    max.min(tool.nozzle_um) as f32 / 1000.
                ));
            }
        }
        let w = options.planning.widths;
        if [w.outer_um, w.inner_um, w.solid_um, w.top_um, w.sparse_um]
            .into_iter()
            .chain(w.first_um)
            .chain(w.first_fill_um)
            .any(|v| v < tool.nozzle_um / 2 || v > tool.nozzle_um.saturating_mul(2))
        {
            warnings.push("Line width outside 0.5–2× nozzle diameter".into());
        }
        // The build box already covers a rectangular bed. Suppress that
        // redundant polygon so resizing the bed edits exactly one bound.
        let [x, y] = machine.bed_um.map(i64::from);
        let corners = [[0, 0], [x, 0], [x, y], [0, y]];
        let rectangular =
            machine.printable.len() == 4 && corners.iter().all(|p| machine.printable.contains(p));
        let area = PrintArea {
            printable: if rectangular {
                vec![]
            } else {
                machine.printable.clone()
            },
            excluded: machine.excluded.clone(),
            reach: tool.reach.clone(),
            reach_height_um: tool.reach_height_um,
        };
        Ok(Resolved {
            procedures: self.procedures(job, &options, &origins, bed_surface)?,
            bed_surface,
            inherited,
            options,
            area,
            origins,
            switch_origins,
            warnings,
        })
    }
}
