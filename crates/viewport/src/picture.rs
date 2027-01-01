//! What one stage gave for one layer. It is small, so it gets made when somebody looks at it.
use crate::paths::{Feature, OVERHANG, SHELL, Stroke, wall_color};
use crate::preview::VertexChunks;
use slicer::{Drawing, Look, Shape};
use std::sync::atomic::AtomicBool;

/// A drawing in GPU buffers, for [`crate::Renderer::set_picture`].
pub struct Picture {
    pub(crate) strokes: VertexChunks,
    pub(crate) count: u32,
    pub(crate) offset: [f32; 2],
    pub(crate) layer: usize,
}

impl Picture {
    /// `offset` is where the object stands, for a drawing in its coordinates.
    /// `None` once `cancel` is set.
    #[must_use]
    pub fn upload(
        drawing: &Drawing,
        offset: [f32; 2],
        layer: usize,
        span: mesh::LayerSpan,
        device: &wgpu::Device,
        cancel: &AtomicBool,
    ) -> Option<Self> {
        let strokes = strokes(drawing, layer, span);
        Some(Self {
            count: strokes.len() as u32,
            strokes: VertexChunks::upload(device, "stage result", &strokes, cancel)?,
            offset: if drawing.on_plate { [0.; 2] } else { offset },
            layer,
        })
    }
}

/// The outline of an area, as that of a feature.
const OUTLINE: f32 = 0.16;
/// The sides of the square that stands for a point.
const POINT: f32 = 0.3;
/// Areas can share an edge. The later look stays above the other there.
const STEP: f32 = 0.002;

fn strokes(drawing: &Drawing, layer: usize, span: mesh::LayerSpan) -> Vec<Stroke> {
    let mut out = Vec::new();
    for (look, shape) in &drawing.shapes {
        let ([r, g, b, profile], rank) = style(*look);
        let mut stroke = |[x, y]: [f32; 2], [u, v]: [f32; 2], width, profile| {
            if [x, y] != [u, v] {
                out.push(Stroke {
                    ends: [x, y, u, v],
                    info: [span.bottom, span.top + f32::from(rank) * STEP, width, layer as f32],
                    color: [r, g, b, profile],
                });
            }
        };
        match shape {
            Shape::Ring(points) => {
                let next = points.iter().cycle().skip(1);
                points.iter().zip(next).for_each(|(&from, &to)| stroke(from, to, OUTLINE, 255));
            }
            Shape::Line { points, width } => {
                points.windows(2).for_each(|ends| stroke(ends[0], ends[1], *width, profile));
            }
            &Shape::Point([x, y]) => stroke([x - POINT / 2., y], [x + POINT / 2., y], POINT, 128),
        }
    }
    out
}

/// The colour with the profile of lines in place of alpha, and which look is above which.
fn style(look: Look) -> ([u8; 4], u8) {
    // As in `vs_path`: lines whose ends join, those of a solid fill, and any other.
    const JOINED: u8 = 255;
    const SOLID: u8 = 128;
    const OPEN: u8 = 0;
    let with = |[r, g, b, _]: [u8; 4], profile| [r, g, b, profile];
    let of = |feature: Feature, profile| with(feature.color(), profile);
    match look {
        Look::Area => (of(Feature::Regions, SOLID), 0),
        Look::Void => ([128, 140, 160, OPEN], 0),
        Look::Sparse => (of(Feature::Infill, OPEN), 1),
        Look::Solid => (of(Feature::SolidPaths, SOLID), 2),
        Look::SubTop => ([255, 178, 219, SOLID], 3),
        Look::Shell => (with(SHELL, SOLID), 4),
        Look::Bottom => (of(Feature::BottomSkin, SOLID), 5),
        Look::Top => (of(Feature::TopSkin, SOLID), 6),
        Look::InnerBridge => (of(Feature::InternalBridge, SOLID), 7),
        Look::AirBridge => (of(Feature::ExternalBridge, SOLID), 8),
        Look::Gap => (of(Feature::Gaps, SOLID), 9),
        Look::Brim => (of(Feature::Footprint, SOLID), 9),
        Look::InnerWall => (wall_color(1), 10),
        Look::OuterWall => (wall_color(0), 11),
        Look::Overhang => (with(OVERHANG, SOLID), 12),
        Look::Travel => ([255, 93, 161, OPEN], 13),
        Look::Wipe => ([255, 255, 255, OPEN], 14),
        Look::Share(share) => (ramp(share), 14),
        Look::Retraction => ([255, 65, 66, JOINED], 15),
        Look::Seam => ([255, 240, 56, JOINED], 16),
    }
}

/// The five stops of `metric_color()` in the shader, which the legend uses, too.
fn ramp(share: u8) -> [u8; 4] {
    const STOPS: [[u8; 3]; 5] =
        [[70, 94, 240], [29, 197, 238], [69, 222, 148], [255, 217, 77], [255, 89, 66]];
    let x = f32::from(share) / 255. * 4.;
    let i = (x as usize).min(3);
    let mix = |c: usize| {
        let [from, to] = [STOPS[i][c], STOPS[i + 1][c]].map(f32::from);
        (from + (to - from) * (x - i as f32)).round() as u8
    };
    [mix(0), mix(1), mix(2), 128]
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPAN: mesh::LayerSpan = mesh::LayerSpan { bottom: 0.4, top: 0.6 };

    fn drawn(shapes: Vec<(Look, Shape)>) -> Vec<Stroke> {
        let mut drawing = Drawing::default();
        drawing.shapes.extend(shapes);
        strokes(&drawing, 2, SPAN)
    }

    #[test]
    fn areas_are_closed_and_lines_are_as_wide_as_their_beads() {
        let points = vec![[0., 0.], [4., 0.], [4., 3.]];
        let ring = drawn(vec![(Look::Top, Shape::Ring(points.clone()))]);
        let ends: Vec<_> = ring.iter().map(|stroke| stroke.ends).collect();
        assert_eq!(ends, [[0., 0., 4., 0.], [4., 0., 4., 3.], [4., 3., 0., 0.]]);
        let [r, g, b, _] = Feature::TopSkin.color();
        assert!(ring.iter().all(|stroke| stroke.color == [r, g, b, 255]));

        let line = drawn(vec![(Look::OuterWall, Shape::Line { points, width: 0.42 })]);
        let ends: Vec<_> = line.iter().map(|stroke| stroke.ends).collect();
        assert_eq!(ends, [[0., 0., 4., 0.], [4., 0., 4., 3.]]);
        assert!(line.iter().all(|stroke| stroke.info[2] == 0.42 && stroke.color == wall_color(0)));
        // The layer is the one that the picture is of, or it would be as dark as those below.
        assert!(line.iter().all(|stroke| stroke.info[0] == SPAN.bottom && stroke.info[3] == 2.));
    }

    #[test]
    fn a_point_is_a_square_around_it_and_nothing_has_no_length() {
        let one = drawn(vec![(Look::Seam, Shape::Point([5., 7.]))]);
        assert_eq!(one.len(), 1);
        let [x, y, u, v] = one[0].ends;
        assert_eq!([(x + u) / 2., y, v], [5., 7., 7.]);
        assert!((u - x - one[0].info[2]).abs() < 1e-6);
        assert!(drawn(vec![(Look::Seam, Shape::Ring(vec![[1., 1.]]))]).is_empty());
        assert!(drawn(vec![(Look::Travel, Shape::Line { points: vec![[1., 1.]; 2], width: 0.1 })]).is_empty());
    }

    #[test]
    fn shares_go_from_one_end_of_the_legend_to_the_other() {
        assert_eq!([ramp(0), ramp(255)], [[70, 94, 240, 128], [255, 89, 66, 128]]);
        let all: std::collections::BTreeSet<_> = (0..=255).map(ramp).collect();
        assert!(all.len() > 200, "{}", all.len());
    }
}
