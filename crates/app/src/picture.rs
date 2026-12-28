//! The result of a selected stage in the viewport. It is made for one layer, when somebody looks
//! at it, and on a worker: a slice does nothing for it, and the UI does not wait.
use crate::{Mode, Slicer, inspector::Selection};
use gpui::{Context, Task};
use mesh::ObjectId;
use slicer::{LayerId, Report};
use std::sync::atomic::AtomicBool;
use viewport::{Picture, wgpu};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Subject {
    /// Of the preview.
    generation: u64,
    object: ObjectId,
    stage: Selection,
    layer: usize,
}

impl Subject {
    fn is_of_stage(&self, other: &Self) -> bool {
        Self { layer: 0, ..*self } == Self { layer: 0, ..*other }
    }
}

/// Which picture the viewport has, and which one a worker makes.
#[derive(Default)]
pub(super) struct Pictures {
    shown: Option<Subject>,
    making: Option<Subject>,
    task: Option<Task<()>>,
}

impl Pictures {
    /// Whether to take the picture away, and which one to make now. While one is in the making,
    /// others wait: only the last of them is wanted in the end.
    fn next(&mut self, wanted: Option<Subject>) -> (bool, Option<Subject>) {
        let stays = |shown: Subject| wanted.is_some_and(|wanted| shown.is_of_stage(&wanted));
        let stale = self.shown.take_if(|shown| !stays(*shown)).is_some();
        if self.making.is_some() || wanted == self.shown {
            return (stale, None);
        }
        self.making = wanted;
        (stale, wanted)
    }

    /// Whether to show a picture that is done. That of another layer is on the way to the wanted
    /// one, as when somebody drags the slider.
    fn finish(&mut self, wanted: Option<Subject>) -> bool {
        let made = self.making.take();
        let shows = made.zip(wanted).is_some_and(|(made, wanted)| made.is_of_stage(&wanted));
        if shows {
            self.shown = made;
        }
        shows
    }
}

/// On a worker thread, inside an autorelease pool, as for a preview.
fn draw(report: &Report, subject: Subject, device: &wgpu::Device) -> Option<Picture> {
    let Subject { object, stage, layer, .. } = subject;
    let slot = report.plan.branches.iter().position(|b| b.id == object)?;
    let view = stage.view(report, &report.plan.branches[slot])?;
    let drawing = view.result(&report.run, LayerId(layer))?.drawing();
    let offset = report.plate.objects[slot].offset();
    let span = report.layers.get(layer)?.span;
    Picture::upload(&drawing, offset, layer, span, device, &AtomicBool::new(false))
}

impl Slicer {
    /// The result that the viewport shows in place of the paths.
    pub(super) fn wanted_picture(&self) -> Option<Subject> {
        let stage = self.inspection.filter(|stage| stage.has_drawing())?;
        let object = self.graph_object?;
        let report = self.slices.result.as_ref()?;
        let shows = self.mode == Mode::Preview && self.playback.current.is_none();
        let known = report.plan.branches.iter().any(|b| b.id == object);
        let (generation, layer) = (self.slices.generation, self.top_layer);
        (shows && known).then_some(Subject { generation, object, stage, layer })
    }

    /// Cheap if nothing is new, so that every change of the view can ask.
    #[cfg(target_os = "macos")]
    pub(super) fn refresh_picture(&mut self, cx: &mut Context<Self>) {
        let (stale, next) = self.pictures.next(self.wanted_picture());
        if stale {
            self.show_picture(None, cx);
        }
        let Some(subject) = next else { return };
        let device = self.gpu.as_ref().map(crate::GpuViewport::device);
        let (Some(device), Some(report)) = (device, self.slices.result.clone()) else {
            self.pictures.making = None;
            return;
        };
        let made = cx.background_executor().spawn(async move {
            objc2::rc::autoreleasepool(|_| draw(&report, subject, &device))
        });
        self.pictures.task = Some(cx.spawn(async move |this, cx| {
            let picture = made.await;
            let _ = this.update(cx, |this, cx| {
                if this.pictures.finish(this.wanted_picture()) {
                    this.show_picture(picture, cx);
                    this.changed(cx);
                } else {
                    this.free_preview(picture, cx);
                    this.refresh_picture(cx);
                }
            });
        }));
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn refresh_picture(&mut self, _: &mut Context<Self>) {}

    #[cfg(target_os = "macos")]
    fn show_picture(&mut self, picture: Option<Picture>, cx: &mut Context<Self>) {
        let old = self.gpu.as_mut().and_then(|gpu| gpu.set_picture(picture));
        self.free_preview(old, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(stage: Selection, layer: usize) -> Subject {
        let mut plate = mesh::Plate::default();
        let object = plate.add("a", mesh::Mesh::cuboid([0.; 3], [1.; 3])).unwrap();
        Subject { generation: 1, object, stage, layer }
    }

    #[test]
    fn one_picture_is_made_at_a_time_and_the_last_one_wanted_comes_next() {
        let mut p = Pictures::default();
        let [first, second, last] = [3, 4, 9].map(|layer| of(Selection::StudioOrder, layer));
        assert_eq!(p.next(Some(first)), (false, Some(first)));
        assert_eq!(p.next(Some(second)), (false, None));
        assert_eq!(p.next(Some(last)), (false, None));
        // The one that is done is of the same stage, so it shows the way.
        assert!(p.finish(Some(last)));
        assert_eq!(p.next(Some(last)), (false, Some(last)));
        assert!(p.finish(Some(last)));
        assert_eq!(p.next(Some(last)), (false, None));
    }

    #[test]
    fn a_picture_of_another_stage_or_preview_never_shows() {
        let mut p = Pictures::default();
        let order = of(Selection::StudioOrder, 3);
        let others = [of(Selection::StudioBrims, 3), Subject { generation: 2, ..order }];
        for other in others.map(Some).into_iter().chain([None]) {
            assert_eq!(p.next(Some(order)), (false, Some(order)));
            assert!(!p.finish(other));
            assert_eq!(p.shown, None);

            assert_eq!(p.next(Some(order)), (false, Some(order)));
            assert!(p.finish(Some(order)));
            assert_eq!(p.next(other), (true, other));
            assert_eq!(p.next(other), (false, None));
            p = Pictures::default();
        }
    }
}
