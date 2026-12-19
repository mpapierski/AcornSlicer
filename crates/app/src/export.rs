//! Build and check an immutable snapshot before opening a local save dialog.
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, div, prelude::*, rgb};
use slicer::Report;
use std::{path::PathBuf, sync::atomic::AtomicBool};

pub(super) fn checked_file(
    engine: &slicer::Slicer,
    registry: &profiles::Registry,
    job: &profiles::Job,
    plate: &mesh::Plate,
    preview: &Report,
) -> Result<plate_archive::LocalGcode, String> {
    let file = plate_archive::export_x1c(engine, registry, job, plate, &AtomicBool::new(false))?;
    if !file.matches_preview(preview) {
        return Err("The checked listing differs from the preview.".into());
    }
    Ok(file)
}

impl Slicer {
    pub(super) fn export_panel(&self, report: &Report, cx: &mut Context<Self>) -> Div {
        let mut panel = div().flex().flex_col().gap_1();
        if self.slices.exporting {
            return panel.child(hint("Checking X1C export…"));
        }
        if self.options != self.profiles.resolved.options
            || report
                .plan
                .branches
                .iter()
                .any(|b| b.strength != self.options.strength)
        {
            return panel.child(hint(
                "Export requires the profile’s path settings and global strength.",
            ));
        }
        if let Err(reason) = report.checked_x1c_preview() {
            return panel.child(hint(format!("X1C export blocked · {reason}")).text_color(rgb(WARN)));
        }
        panel = panel
            .child(
                button("export-x1c", "Export X1C G-code…", false)
                    .on_click(cx.listener(|s, _, _, cx| s.export_file(cx))),
            )
            .child(hint(
                "Local file · PLA Basic · textured PEI · physically unverified",
            ));
        match &self.slices.export_note {
            Some(Ok(note)) => panel.child(hint(note.clone()).text_color(rgb(ACCENT_HOVER))),
            Some(Err(note)) => panel.child(hint(note.clone()).text_color(rgb(WARN))),
            None => panel,
        }
    }

    fn export_file(&mut self, cx: &mut Context<Self>) {
        if self.slices.exporting || !self.slices_current() || self.slices.running.is_some() {
            return;
        }
        let Some(preview) = self.slices.result.clone() else {
            return;
        };
        let plate = self.plate.clone();
        let job = self.profiles.job.clone();
        let registry = self.profiles.registry.clone();
        let slicer = self.slicer.clone();
        let generation = self.slices.generation;
        self.slices.exporting = true;
        self.slices.export_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome: Result<Option<String>, String> = async {
                let file = cx
                    .background_executor()
                    .spawn(async move { checked_file(&slicer, &registry, &job, &plate, &preview) })
                    .await?;
                let current = |s: &Slicer| s.slices_current() && s.slices.generation == generation;
                let picker = this
                    .update(cx, |s, cx| {
                        let dir = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
                        current(s).then(|| cx.prompt_for_new_path(&dir, Some("plate-x1c.gcode")))
                    })
                    .map_err(|e| e.to_string())?
                    .ok_or("Preview changed before export.")?;
                let Some(path) = picker
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?
                else {
                    return Ok(None);
                };
                if !this.update(cx, |s, _| current(s)).map_err(|e| e.to_string())? {
                    return Err("Preview changed. Export the current slice again.".into());
                }
                cx.background_executor()
                    .spawn(async move {
                        file.save(&path)?;
                        Ok(Some(format!("Saved {}", path.display())))
                    })
                    .await
            }
            .await;
            let _ = this.update(cx, |s, cx| {
                s.slices.exporting = false;
                s.slices.export_note = outcome.transpose();
                cx.notify();
            });
        })
        .detach();
    }
}
