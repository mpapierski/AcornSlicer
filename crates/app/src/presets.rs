//! Sidebar state and publication of a coherent profile selection. A failed
//! resolution leaves both the previous job and the editable plate untouched.
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, KeyDownEvent, div, prelude::*, px, rgb};
use profiles::{BedSurface, Id, Job, OptionKey, PrintOptions, Registry, Resolved};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Picker {
    Printer,
    Nozzle,
    Tool,
    Filament,
    Surface,
    Process,
}
use Picker::*;

#[derive(Clone)]
enum Choice {
    Config(Id),
    Tool(usize),
    Material(Id),
    Surface(Option<BedSurface>),
    Process(Id),
}

pub(super) struct Profiles {
    pub registry: Arc<Registry>,
    pub job: Job,
    pub resolved: Arc<Resolved>,
    picker: Option<Picker>,
    filter: String,
    details: bool,
    loading: bool,
    unavailable: BTreeSet<Id>,
    error: Option<String>,
}

impl Default for Profiles {
    fn default() -> Self {
        let registry = Registry::native();
        let job = registry.initial_job();
        let resolved = Arc::new(registry.resolve(&job).unwrap());
        Self {
            registry: Arc::new(registry),
            job,
            resolved,
            picker: None,
            filter: String::new(),
            details: false,
            loading: true,
            unavailable: BTreeSet::new(),
            error: None,
        }
    }
}

impl Profiles {
    pub fn close(&mut self) {
        self.picker = None;
        self.filter.clear();
    }
    fn select(&self, choice: Choice) -> Result<Job, String> {
        let mut job = self.job.clone();
        match choice {
            Choice::Config(id) => return self.registry.job_for(&id, Some(&job)),
            Choice::Tool(tool) => job.active_tool = tool,
            Choice::Material(id) => job.materials[job.active_tool] = id,
            Choice::Surface(surface) => job.overrides.bed_surface = surface,
            Choice::Process(id) => job.process = id,
        }
        Ok(job)
    }
    /// The job with another value of a setting. It keeps none of its own that the presets give
    /// anyway. Some of those follow another setting that the job can have a value for.
    fn edited(&self, key: OptionKey, options: &PrintOptions) -> Result<Job, String> {
        let mut job = self.job.clone();
        job.overrides.reset(key);
        if key.get(&self.registry.resolve(&job)?.options) != key.get(options) {
            job.overrides.capture(key, options);
        }
        Ok(job)
    }
    fn apply(&mut self, job: Job, options: &mut PrintOptions) -> Result<(), String> {
        let resolved = self.registry.resolve(&job)?;
        *options = resolved.options;
        self.resolved = Arc::new(resolved);
        self.job = job;
        Ok(())
    }
    /// What Studio would print with and we do not, by the chosen presets. The first ones are enough
    /// to see that the print will be another one.
    fn differences_shown(&self) -> Vec<String> {
        const SHOWN: usize = 3;
        let (r, job) = (&self.registry, &self.job);
        let metas = [
            &r.printers[&job.printer].meta,
            &r.materials[&job.materials[job.active_tool]].meta,
            &r.processes[&job.process].meta,
        ];
        let all: Vec<_> = metas.into_iter().flat_map(|meta| meta.differences()).collect();
        if all.is_empty() {
            return Vec::new();
        }
        let plain = |text: &&str| format!("· {}", text.trim_start_matches("Unsupported "));
        let mut lines = vec!["Bambu Studio prints these values of the presets, and this app does not:".to_owned()];
        lines.extend(all.iter().take(SHOWN).map(plain));
        if all.len() > SHOWN {
            lines.push(format!("· and {} more, see the details", all.len() - SHOWN));
        }
        lines
    }
    fn entries(&self, picker: Picker) -> Vec<(String, Choice, bool)> {
        let r = &self.registry;
        let j = &self.job;
        let printer = &r.printers[&j.printer].data;
        let nozzle = |id: &Id| r.printers[id].data.tools[0].nozzle_um;
        let active = nozzle(&j.printer);
        let mut entries: Vec<_> = match picker {
            Printer => {
                // One row per model. Keep the current nozzle if possible,
                // then prefer the closest available configuration to 0.4 mm.
                let mut models = BTreeMap::new();
                for (id, p) in &r.printers {
                    let key = (&id.vendor, &p.data.machine.model);
                    let rank = |id: &Id| {
                        (
                            self.unavailable.contains(id),
                            nozzle(id) != active,
                            nozzle(id).abs_diff(400),
                        )
                    };
                    let best = models.entry(key).or_insert(id);
                    if rank(id) < rank(best) || id == &j.printer {
                        *best = id;
                    }
                }
                models
                    .into_iter()
                    .map(|((vendor, model), id)| {
                        let label = if model.to_lowercase().starts_with(&vendor.to_lowercase())
                            || &**vendor == "Bambulab"
                        {
                            model.to_owned()
                        } else {
                            format!("{vendor} · {model}")
                        };
                        (label, Choice::Config(id.clone()), id == &j.printer)
                    })
                    .collect()
            }
            Nozzle => r
                .printers
                .iter()
                .filter(|(id, p)| {
                    id.vendor == j.printer.vendor && p.data.machine.model == printer.machine.model
                })
                .map(|(id, _)| {
                    let label = format!("{} mm", nozzle(id) as f32 / 1000.);
                    (label, Choice::Config(id.clone()), *id == j.printer)
                })
                .collect(),
            Tool => printer
                .tools
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    (
                        format!("Tool {} · {} mm", i + 1, t.nozzle_um as f32 / 1000.),
                        Choice::Tool(i),
                        j.active_tool == i,
                    )
                })
                .collect(),
            Filament => r
                .materials_for(&j.printer)
                .map(|id| {
                    (
                        id.name.to_string(),
                        Choice::Material(id.clone()),
                        id == &j.materials[j.active_tool],
                    )
                })
                .collect(),
            Surface => {
                let material = &r.materials[&j.materials[j.active_tool]].data;
                let mut entries = vec![(
                    "Profile default".to_owned(),
                    Choice::Surface(None),
                    j.overrides.bed_surface.is_none(),
                )];
                entries.extend(material.surfaces.iter().map(|(&surface, targets)| {
                    (
                        format!(
                            "{} · {} / {} °C",
                            surface.label(),
                            targets.first.value,
                            targets.regular.value
                        ),
                        Choice::Surface(Some(surface)),
                        j.overrides.bed_surface == Some(surface),
                    )
                }));
                entries
            }
            Process => r
                .processes_for(&j.printer)
                .map(|id| (id.name.to_string(), Choice::Process(id.clone()), id == &j.process))
                .collect(),
        };
        for (label, choice, _) in &mut entries {
            if let Choice::Config(id) = choice
                && self.unavailable.contains(id)
            {
                label.push_str(" · No compatible preset");
            }
        }
        let query = self.filter.to_lowercase();
        entries.retain(|(label, _, _)| label.to_lowercase().contains(&query));
        entries
    }
}

/// The colours that the view draws on the bed.
fn area_legend(area: &slicer::PrintArea) -> String {
    let drawn = [
        (!area.printable.is_empty(), "Green · printable area"),
        (!area.excluded.is_empty(), "Red · excluded area"),
        (!area.reach.is_empty(), "Amber · tool reach"),
    ];
    drawn.into_iter().filter_map(|(there, text)| there.then_some(text)).collect::<Vec<_>>().join("   ")
}

impl Slicer {
    pub(super) fn load_profiles(cx: &mut Context<Self>) {
        let work = cx.background_executor().spawn(async {
            let registry = Registry::local();
            let unavailable = registry
                .printers
                .keys()
                .filter(|id| registry.job_for(id, None).is_err())
                .cloned()
                .collect();
            (registry, unavailable)
        });
        cx.spawn(async move |this, cx| {
            let (registry, unavailable) = work.await;
            let _ = this.update(cx, |s, cx| {
                s.profiles.registry = Arc::new(registry);
                s.profiles.unavailable = unavailable;
                s.profiles.loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn set_job(&mut self, job: Result<Job, String>, cx: &mut Context<Self>) {
        self.profiles.close();
        match job.and_then(|job| self.profiles.apply(job, &mut self.options)) {
            Ok(()) => {
                self.profiles.error = None;
                self.sync_bed();
                self.plate_changed(cx);
            }
            Err(e) => {
                self.profiles.error = Some(e);
                cx.notify();
            }
        }
    }

    pub(super) fn update_global(&mut self, key: OptionKey, options: PrintOptions, cx: &mut Context<Self>) {
        self.set_job(self.profiles.edited(key, &options), cx);
    }
    pub(super) fn reset_global(&mut self, key: OptionKey, cx: &mut Context<Self>) {
        self.editing = None;
        let mut job = self.profiles.job.clone();
        job.overrides.reset(key);
        self.set_job(Ok(job), cx);
    }

    pub(super) fn profile_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(picker) = self.profiles.picker else {
            return false;
        };
        match event.keystroke.key.as_str() {
            "escape" => self.profiles.close(),
            "backspace" => {
                self.profiles.filter.pop();
            }
            "enter" => {
                if let Some((_, choice, _)) = self.profiles.entries(picker).into_iter().next() {
                    self.set_job(self.profiles.select(choice), cx);
                }
            }
            _ => {
                if let Some(c) = &event.keystroke.key_char
                    && !event.keystroke.modifiers.platform
                    && self.profiles.filter.len() < 80
                {
                    self.profiles.filter.push_str(c);
                }
            }
        }
        cx.notify();
        true
    }

    fn selector(&self, kind: Picker, label: &'static str, value: String, cx: &mut Context<Self>) -> Div {
        let open = self.profiles.picker == Some(kind);
        let field = div()
            .id(("preset", kind as usize))
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(rgb(if open { ACCENT } else { PANEL_BORDER }))
            .bg(rgb(FIELD_BG))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(TEXT_DIM)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(value),
            )
            .child(hint(if open { "▴" } else { "▾" }))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.commit_edit(cx);
                s.profiles.close();
                if !open {
                    s.profiles.picker = Some(kind);
                }
                cx.notify();
            }));
        let mut group = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .min_w_0()
            .flex_none()
            .child(hint(label))
            .child(field);
        if open {
            let entries = self.profiles.entries(kind);
            let mut list = div()
                .id(("profile-list", kind as usize))
                .overflow_y_scroll()
                .max_h(px(202.))
                .bg(rgb(FIELD_BG))
                .rounded_md()
                .px_1()
                .py_1()
                .text_xs();
            if entries.is_empty() {
                list = list.child(hint("No matching profiles").p_1());
            }
            for (i, (text, choice, selected)) in entries.into_iter().enumerate() {
                list =
                    list.child(
                        div()
                            .id(("choose-profile", i))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .when(selected, |d| d.text_color(rgb(ACCENT_HOVER)).bg(rgb(0x263e34)))
                            .hover(|d| d.bg(rgb(0x3a4048)))
                            .child(text)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.set_job(s.profiles.select(choice.clone()), cx)
                            })),
                    );
            }
            let query = &self.profiles.filter;
            group = group
                .child(hint(if query.is_empty() {
                    "Type to filter · Esc to close".into()
                } else {
                    format!("Filter · {query}▏")
                }))
                .child(list);
        }
        group
    }

    pub(super) fn render_firmware(&self, cx: &mut Context<Self>) -> Div {
        use slicer::Dialect;
        let current = self.profiles.job.overrides.dialect;
        let inherited = self.profiles.resolved.inherited.planning.job.firmware.dialect;
        let mut row = div().flex().gap_1().items_center();
        for (id, label, dialect) in [
            ("profile-dialect", "Profile", None),
            ("marlin-dialect", "Marlin", Some(Dialect::Marlin)),
            ("klipper-dialect", "Klipper", Some(Dialect::Klipper)),
        ] {
            row = row.child(
                scope_pill(id, label, dialect == current)
                    .px_2()
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let mut job = s.profiles.job.clone();
                        job.overrides.dialect = dialect;
                        s.set_job(Ok(job), cx);
                    })),
            );
        }
        let group = settings_group("Firmware")
            .child(row)
            .child(hint(format!("The profile has {inherited:?}.")));
        match self.profiles.resolved.procedures.policy {
            slicer::procedures::FirmwarePolicy::Generic => {
                group.child(hint("Generic startup and shutdown. The listing is only to look at."))
            }
            slicer::procedures::FirmwarePolicy::X1Carbon => group
                .child(hint(
                    "Profile runs the scripts of the X1 Carbon. Marlin and Klipper give a generic listing, only to look at.",
                ))
                .child(self.render_switch(slicer::Switch::TimeLapse, cx)),
        }
    }

    pub(super) fn render_profiles(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.profiles;
        let job = &state.job;
        let r = &state.registry;
        let printer = &r.printers[&job.printer];
        let config = &printer.data;
        let tool = &config.tools[job.active_tool];
        let material = &job.materials[job.active_tool];
        let mat = &r.materials[material];
        let process = &r.processes[&job.process];
        let mut block = div()
            .mx_3()
            .pt_2()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(self.selector(Printer, "Printer", config.machine.model.clone(), cx));
        let nozzle = self.selector(
            Nozzle,
            "Nozzle",
            format!("{} mm", tool.nozzle_um as f32 / 1000.),
            cx,
        );
        block = if config.tools.len() > 1 {
            block.child(
                div().flex().items_start().gap_2().child(nozzle.flex_1()).child(
                    self.selector(
                        Tool,
                        "Active tool",
                        format!("Tool {} of {}", job.active_tool + 1, config.tools.len()),
                        cx,
                    )
                    .flex_1(),
                ),
            )
        } else {
            block.child(nozzle)
        };
        block = block
            .child(self.selector(Filament, "Filament", material.family().to_owned(), cx))
            .child(self.selector(Process, "Process", job.process.family().to_owned(), cx));
        if !mat.data.surfaces.is_empty() {
            let surface = state
                .resolved
                .bed_surface
                .map_or("Select a plate", BedSurface::label);
            block = block.child(self.selector(Surface, "Build plate", surface.into(), cx));
        }
        if !job.overrides.is_empty() {
            block = block.child(
                div()
                    .flex()
                    .justify_between()
                    .child(hint("Modified").text_color(rgb(WARN)))
                    .child(
                        small_button("reset-job", "Reset profile edits")
                            .text_color(rgb(ACCENT_HOVER))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.editing = None;
                                let mut job = s.profiles.job.clone();
                                job.overrides = Default::default();
                                s.set_job(Ok(job), cx);
                            })),
                    ),
            );
        }
        if state.loading {
            block = block.child(hint("Reading local profiles…"));
        }
        for warning in state.error.iter().chain(&state.resolved.warnings) {
            block = block.child(hint(warning.clone()).text_color(rgb(WARN)));
        }
        block = block.children(state.differences_shown().into_iter().map(|text| hint(text).text_color(rgb(WARN))));
        let outside = state.resolved.placement_warnings(&self.plate);
        if outside > 0 {
            block = block
                .child(
                    hint(format!(
                        "{outside} object bounds may exceed the printable region."
                    ))
                    .text_color(rgb(WARN)),
                )
                .child(
                    small_button("arrange-profile", "Arrange on bed")
                        .text_color(rgb(ACCENT_HOVER))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.commit_edit(cx);
                            s.plate.arrange();
                            s.plate_changed(cx);
                        })),
                );
        }
        let parts = [
            ("Printer", &job.printer, &printer.meta),
            ("Filament", material, &mat.meta),
            ("Process", &job.process, &process.meta),
        ];
        let unsupported = parts.iter().map(|(_, _, m)| m.unsupported.len()).sum::<usize>();
        let arrow = if state.details { "▾" } else { "▸" };
        block = block.child(
            div()
                .id("profile-info")
                .py_1()
                .text_xs()
                .cursor_pointer()
                .text_color(rgb(ACCENT_HOVER))
                .child(format!(
                    "{arrow} {} · Profile details · {unsupported} unused settings",
                    job.printer.vendor
                ))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.profiles.details = !s.profiles.details;
                    cx.notify();
                })),
        );
        let area = &state.resolved.area;
        if !area_legend(area).is_empty() {
            block = block.child(hint(area_legend(area)));
        }
        if state.details {
            let degrees = |value: Option<u32>| value.map_or("—".into(), |v| format!("{v} °C"));
            let count = parts.iter().map(|(_, _, m)| m.procedures.len()).sum::<usize>();
            let mut detail = div()
                .id("profile-details")
                .max_h(px(245.))
                .overflow_y_scroll()
                .rounded_md()
                .bg(rgb(FIELD_BG))
                .p_2()
                .text_xs()
                .flex()
                .flex_col()
                .gap_1()
                .child(format!("{} · {}", job.printer.vendor, printer.meta.version))
                .child(hint(format!("{} · {count} scripts", config.firmware.dialect)))
                .when(&*job.printer.vendor != "Built-in", |d| {
                    d.child(hint("The values for a nozzle with standard flow · always classic walls"))
                })
                .child(hint(format!(
                    "{} · nozzle {} · bed {}",
                    mat.data.kind,
                    degrees(mat.data.nozzle_c),
                    degrees(Some(state.resolved.options.planning.job.thermal.bed_c).filter(|v| *v > 0))
                )))
                .child(hint(format!(
                    "Tool {} · layer range {}–{} mm",
                    job.active_tool + 1,
                    tool.layer_range_um[0] as f32 / 1000.,
                    tool.layer_range_um[1] as f32 / 1000.
                )));
            for (role, id, meta) in parts {
                detail = detail.child(format!("{role} · {}", id.name));
                for warning in &meta.diagnostics {
                    detail = detail.child(hint(warning.clone()).text_color(rgb(WARN)));
                }
                if !meta.procedures.is_empty() {
                    detail = detail.child(hint(format!(
                        "Scripts · {}",
                        meta.procedures.keys().cloned().collect::<Vec<_>>().join(", ")
                    )));
                }
                if !meta.unsupported.is_empty() {
                    detail = detail.child(hint(format!("Unused settings · {}", meta.unsupported.join(", "))));
                }
            }
            for error in &r.diagnostics {
                detail = detail.child(hint(error.clone()).text_color(rgb(WARN)));
            }
            block = block.child(detail);
        }
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::OptionEditor;
    use slicer::Sequence;

    #[test]
    fn installed_x1c_selection_exports_only_the_current_preview() {
        let supplied = std::env::var_os("SLICER_BBL_MANIFEST");
        let path = supplied
            .as_ref()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json".into());
        if supplied.is_none() && !path.is_file() {
            return;
        }
        let mut state = Profiles::default();
        Arc::get_mut(&mut state.registry)
            .unwrap()
            .import_manifest(&path)
            .unwrap();
        state.filter = "X1 Carbon".into();
        let choice = state
            .entries(Printer)
            .into_iter()
            .find(|(label, _, _)| label == "Bambu Lab X1 Carbon")
            .unwrap()
            .1;
        let mut options = state.resolved.options;
        let selected = state.select(choice).unwrap();
        state.apply(selected, &mut options).unwrap();
        assert_eq!(options, state.resolved.options);
        let mut plate = mesh::Plate::new(options.bed_size);
        let mesh = match std::env::var_os("SLICER_TEST_STL") {
            Some(p) => mesh::parse_stl(&std::fs::read(p).unwrap()).unwrap(),
            None => mesh::Mesh::cuboid([0.; 3], [20., 20., 5.]),
        };
        let id = plate.add("model", mesh).unwrap();
        let engine = slicer::Slicer::default();
        let slice = |plate: &mesh::Plate| {
            plate_archive::slice_preview(
                &engine,
                &state.registry,
                &state.job,
                plate,
                Some(options),
                &Default::default(),
                &std::sync::atomic::AtomicBool::new(false),
            )
            .unwrap()
        };
        let published = slice(&plate);
        let preview = published.report;
        preview.checked_x1c_preview().unwrap();
        let file = crate::export::checked_file(&preview, published.file.as_ref().ok()).unwrap();
        assert_eq!(file.layers, preview.layer_times.len());
        let output = std::env::temp_dir().join(format!("slicer-profile-{}.gcode", std::process::id()));
        file.save(&output).unwrap();
        let saved = std::fs::read_to_string(&output).unwrap();
        std::fs::remove_file(output).unwrap();
        assert_eq!(saved.len(), file.byte_len());
        let listing = preview.gcode.as_str();
        assert!(saved.contains(&listing[listing.find("M73 P0 R").unwrap()..]));
        if let Some(expected) = std::env::var_os("SLICER_TEST_EXPECTED_GCODE") {
            assert!(
                saved.as_bytes() == std::fs::read(expected).unwrap(),
                "CLI and desktop files differ"
            );
        }
        plate.get_mut(id).unwrap().offset[0] += 1.;
        let moved = slice(&plate);
        assert!(
            crate::export::checked_file(&moved.report, Some(file))
                .err()
                .unwrap()
                .contains("differs from the preview")
        );
    }

    #[test]
    fn selector_keeps_job_controls_edits_and_coordinates_between_configurations() {
        let mut state = Profiles::default();
        let mut o = state.resolved.options;
        let mut plate = mesh::Plate::new(o.bed_size);
        let id = plate
            .add("block", mesh::Mesh::cuboid([0.; 3], [5., 5., 1.]))
            .unwrap();
        plate.get_mut(id).unwrap().offset = [190., 60.];
        state.job.overrides.wipe = Some(true);
        state.job.overrides.sequence = Some(Sequence::ByObject);
        o.strength.walls = 7;
        state.job.overrides.capture(OptionKey::Walls, &o);
        state.filter = "comp".into();
        let entries = state.entries(Printer);
        assert_eq!(entries.len(), 1);
        let job = state.select(entries[0].1.clone()).unwrap();
        state.apply(job, &mut o).unwrap();
        state.resolved.update_plate(&mut plate);
        assert_eq!(plate.get(id).unwrap().offset, [190., 60.]);
        assert_eq!(state.resolved.placement_warnings(&plate), 1);
        assert_eq!(o.bed_size, [180., 180.]);
        assert_eq!(o.strength.walls, 7);
        assert!(o.planning.wipe.enabled);
        assert_eq!(o.planning.sequence, Sequence::ByObject);
        state.close();
        assert_eq!(state.entries(Printer).len(), 2);
        let nozzle = state
            .entries(Nozzle)
            .into_iter()
            .find(|x| x.0 == "0.6 mm")
            .unwrap();
        let mut job = state.select(nozzle.1).unwrap();
        job.overrides.reset(OptionKey::Walls);
        state.apply(job, &mut o).unwrap();
        assert_eq!(o.slice.layer_height, 0.3);
        assert_eq!(o.strength.walls, 2);
        plate.arrange();
        assert_eq!(state.resolved.placement_warnings(&plate), 0);
    }

    /// The listing of such a preset is not the one of Studio, so it must not need a search.
    #[test]
    fn values_of_a_preset_that_nobody_follows_are_shown() {
        let mut state = Profiles::default();
        assert!(state.differences_shown().is_empty());
        let process = state.job.process.clone();
        let mut say = |text: &str| {
            let meta = &mut Arc::get_mut(&mut state.registry).unwrap().processes.get_mut(&process).unwrap().meta;
            meta.diagnostics.push(text.into());
            state.differences_shown()
        };
        // That is about the printers of the preset.
        assert!(say("Unevaluated condition · compatible_printers_condition").is_empty());
        let shown = say("Unsupported seam_position · front, aligned instead");
        assert_eq!(shown[1..], ["· seam_position · front, aligned instead"]);
        for key in ["skirt_loops · 2", "draft_shield · 1", "raft_layers · 3"] {
            say(&format!("Unsupported {key}"));
        }
        let shown = state.differences_shown();
        assert_eq!(shown.len(), 5);
        assert_eq!(shown[3..], ["· draft_shield · 1", "· and 1 more, see the details"]);
    }

    /// Some values follow others. One that is typed stays, also if the preset has the same one, and
    /// what the job has for the other one leads elsewhere.
    #[test]
    fn a_typed_value_is_kept_while_another_edit_leads_elsewhere() {
        use OptionKey::*;
        let mut state = Profiles::default();
        let process = state.job.process.clone();
        let process = Arc::get_mut(&mut state.registry).unwrap().processes.get_mut(&process).unwrap();
        process.data.speeds.sparse_percent = Some(100.);
        for (leads, value, follows) in [
            (DefaultAccel, 5000., SparseAccel),
            (WallSpeed, 30., SmallLoopSpeed),
            (SkinSpeed, 20., VerticalShellSpeed),
        ] {
            let mut state = Profiles { job: state.job.clone(), registry: state.registry.clone(), ..Profiles::default() };
            let mut o = state.resolved.options;
            state.apply(state.job.clone(), &mut o).unwrap();
            let preset = follows.get(&o);
            let mut edit = |state: &mut Profiles, key: OptionKey, value| {
                key.set(&mut o, value);
                state.apply(state.edited(key, &o).unwrap(), &mut o).unwrap();
                follows.get(&o)
            };
            let followed = edit(&mut state, leads, value);
            assert_ne!(followed, preset, "{leads:?}");
            assert_eq!(edit(&mut state, follows, preset), preset, "{follows:?}");
            assert!(state.job.overrides.contains(follows));
            // What the preset gives anyway is no value of the job.
            assert_eq!(edit(&mut state, follows, followed), followed, "{follows:?}");
            assert!(!state.job.overrides.contains(follows));
        }
    }

    #[test]
    fn the_legend_names_what_the_view_draws() {
        let mut area = slicer::PrintArea::default();
        assert_eq!(area_legend(&area), "");
        let corner = vec![[0, 0], [1000, 0], [0, 1000]];
        area.printable = corner.clone();
        assert_eq!(area_legend(&area), "Green · printable area");
        area.excluded = vec![corner];
        assert_eq!(area_legend(&area), "Green · printable area   Red · excluded area");
    }

    /// A value of a preset that a field cannot hold could not be typed again.
    #[test]
    fn values_of_presets_fit_into_their_fields() {
        let mut registry = Registry::native();
        let installed = std::path::Path::new("/Applications/BambuStudio.app/Contents/Resources/profiles/BBL.json");
        if installed.is_file() {
            registry.import_manifest(installed).unwrap();
        }
        for printer in registry.printers.keys() {
            let Ok(job) = registry.job_for(printer, None) else { continue };
            let options = registry.resolve(&job).unwrap().options;
            for key in OptionKey::ALL {
                let (value, spec) = (key.get(&options), key.spec());
                assert!((spec.min..=spec.max).contains(&value), "{key:?} is {value} for {}", printer.name);
            }
        }
    }

    #[test]
    fn surface_picker_and_profile_default_update_the_same_job() {
        use profiles::{BedTargets, Sourced};
        let mut state = Profiles::default();
        let mut options = state.resolved.options;
        let mat = Arc::get_mut(&mut state.registry)
            .unwrap()
            .materials
            .get_mut(&state.job.materials[0])
            .unwrap();
        for (surface, temperature) in [(BedSurface::HighTemp, 55), (BedSurface::TexturedPei, 61)] {
            let target = Sourced {
                value: temperature,
                origin: "Test filament".into(),
            };
            mat.data.surfaces.insert(
                surface,
                BedTargets {
                    first: target.clone(),
                    regular: target,
                },
            );
        }
        state.filter = "high temp".into();
        let entries = state.entries(Surface);
        assert_eq!(entries.len(), 1);
        let job = state.select(entries[0].1.clone()).unwrap();
        state.apply(job, &mut options).unwrap();
        assert_eq!(state.resolved.bed_surface, Some(BedSurface::HighTemp));
        assert_eq!(options.planning.job.thermal.first_bed_c, 55);
        assert!(!state.job.overrides.is_empty());
        state.close();
        let reset = state.select(state.entries(Surface)[0].1.clone()).unwrap();
        state.apply(reset, &mut options).unwrap();
        assert_eq!(state.resolved.bed_surface, Some(BedSurface::TexturedPei));
        assert_eq!(options.planning.job.thermal.bed_c, 61);
        assert!(state.job.overrides.is_empty());
    }

    #[test]
    fn failed_selections_do_not_publish_partial_settings() {
        let mut state = Profiles::default();
        let mut options = state.resolved.options;
        let old = state.resolved.clone();
        let mut job = state.job.clone();
        job.process = Id::new("missing", "process");
        assert!(state.apply(job, &mut options).is_err());
        assert_eq!(options, old.options);
        assert!(Arc::ptr_eq(&old, &state.resolved));
        assert_eq!(state.job.process.name.as_ref(), "0.20 mm Standard");
    }
}
