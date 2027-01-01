//! Save only the immutable file checked with the current preview.
use crate::{Slicer, widgets::*};
use gpui::{Context, Div, div, prelude::*, rgb};
use slicer::Report;
use std::path::PathBuf;

pub(super) fn checked_file<'a>(
    preview: &Report,
    file: Option<&'a plate_archive::LocalGcode>,
) -> Result<&'a plate_archive::LocalGcode, String> {
    let graph = preview
        .plan
        .export
        .as_ref()
        .ok_or("Requires a complete X1 Carbon preview and replay")?;
    preview
        .run
        .output(&graph.file)
        .ok_or("Missing checked X1C file")?
        .as_ref()
        .map_err(Clone::clone)?;
    file.filter(|f| f.matches_preview(preview))
        .ok_or_else(|| "The checked listing differs from the preview.".into())
}

impl Slicer {
    pub(super) fn export_panel(&self, report: &Report, cx: &mut Context<Self>) -> Div {
        let mut panel = div().flex().flex_col().gap_1();
        if self.slices.exporting {
            return panel.child(hint("Saving X1C export…"));
        }
        let warning = match checked_file(report, self.slices.file.as_deref()) {
            Ok(file) => file.warning.clone(),
            Err(reason) => {
                return panel.child(hint(format!("X1C export blocked · {reason}")).text_color(rgb(WARN)));
            }
        };
        panel = panel
            .children(warning.map(|text| hint(format!("Check first · {text}")).text_color(rgb(WARN))))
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
        let Some(file) = self.slices.file.clone() else {
            return;
        };
        if checked_file(&preview, Some(&file)).is_err() {
            return;
        }
        let generation = self.slices.generation;
        self.slices.exporting = true;
        self.slices.export_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome: Result<Option<String>, String> = async {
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
                        // The panel has asked whether to replace a file that is there.
                        file.save_over(&path)?;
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
