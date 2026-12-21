// SPDX-License-Identifier: AGPL-3.0-only
//! Studio's FillConcentricInternal / FillFloatingConcentric use Arachne.
//! Classify generated bands by their support and assemble the raster.
//! Retain the offset generator for projected masks and ambiguous diagrams.
use super::{NARROW_RADIUS_UM, SolidDraft, SolidPath, SolidPaths, continuity::Strategy};
use crate::{
    ConnectedInfill, Direction, Regions, Ring,
    bead::Line,
    geometry::{self, Insets},
};
use pipeline::{Artifact, Result, Stage};

#[derive(Hash)]
pub(super) struct Generate {
    pub fitted: bool,
    pub line: Line,
    pub nozzle_um: u32,
}

#[derive(Hash)]
pub(super) struct Inputs {
    pub bands: Artifact<SolidPaths>,
    pub groups: Artifact<Vec<super::bands::Group>>,
    /// Only projected rasters need to read the original wall boundary.
    pub interior: Option<Artifact<Regions>>,
    pub lower: Option<Artifact<Regions>>,
    pub contact: Option<Artifact<geometry::FineRegions>>,
    pub strands: Option<Artifact<ConnectedInfill>>,
    pub rows: Option<(Artifact<Regions>, Direction)>,
}

impl Stage for Generate {
    type Input = Option<Inputs>;
    type Output = SolidDraft;
    const NAME: &'static str = "Solid strokes";
    const VERSION: u32 = 11;
    fn settings(&self) -> String {
        format!(
            "{} · {:.2} mm nozzle · covered rows and concentric shells",
            self.line,
            self.nozzle_um as f64 / 1000.
        )
    }
    fn run(&self, inputs: &Self::Input) -> Result<SolidDraft> {
        self.line.validate()?;
        if self.nozzle_um == 0 {
            return Err("Expected positive nozzle diameter".into());
        }
        let mut draft = SolidDraft::default();
        let Some(Inputs {
            bands,
            groups,
            interior,
            lower,
            contact,
            strands,
            rows,
        }) = inputs
        else {
            return Ok(draft);
        };
        let interior = || interior.as_deref().ok_or("Missing solid interior");
        if let Some((area, direction)) = rows {
            // Endpoints retain overlap. Only the return turns need to fit
            // the unexpanded, wall-free interior.
            if self.fitted {
                draft.fitted_rows(area, *direction, self.line)?;
            } else {
                draft.raw = SolidPaths::raster(area, *direction, self.line)?;
                draft.record(
                    0,
                    geometry::intersection(area, interior()?)?,
                    Strategy::Raster,
                );
            }
        }
        let contact = lower
            .as_ref()
            .filter(|_| self.fitted)
            .map(|mask| match contact {
                Some(fine) => geometry::BandContact::from_grid(fine),
                None => geometry::BandContact::new(mask),
            });
        let mut unsupported = None;
        for group in groups.iter() {
            let part = &group.part;
            let vertical = if let Some(contact) = &contact {
                contact.touches(part)?
            } else if let Some(lower) = lower {
                !geometry::intersection(&geometry::expand(part, 1)?, lower)?.is_empty()
            } else {
                false
            };
            let surface_start = draft.raw.paths.len();
            for band in &group.islands {
                let paths = &mut draft.raw;
                let first = paths.paths.len();
                for index in band.traversal(vertical) {
                    let original = &bands.paths[index];
                    let mut path = original.clone();
                    // FillConcentricInternal orders every opening of an
                    // island together. Floating tracks follow the local
                    // dependencies between neighbouring insets.
                    path.pass = if !vertical && !path.widths_um.is_empty() {
                        first
                    } else {
                        first + (original.pass - band.range.start)
                    };
                    path.vertical = vertical;
                    paths.paths.push(path);
                }
                let strategy = if vertical && let Some(lower) = lower {
                    if unsupported.is_none() {
                        unsupported = Some(Insets::new(lower).at(self.line.pitch_um)?);
                    }
                    self.cross_long_spans(
                        &band.material,
                        unsupported.as_ref().unwrap(),
                        strands.as_deref(),
                        first,
                        paths,
                    )?
                } else {
                    Strategy::Strip
                };
                if self.fitted {
                    for path in &mut paths.paths[first..] {
                        path.component = Some(first);
                    }
                }
                draft.record(first, band.material.clone(), strategy);
            }
            // One call to FillConcentricInternal / FillFloatingConcentric
            // owns every clipped sibling of this surface. Transverse safety
            // rows and offset fallbacks keep their existing separate passes.
            if self.fitted && group.islands.len() > 1 {
                let paths = &draft.raw.paths[surface_start..];
                if !paths.is_empty() && paths.iter().all(|p| !p.widths_um.is_empty()) {
                    draft
                        .shared_surfaces
                        .push(surface_start..draft.raw.paths.len());
                }
            }
        }
        Ok(draft)
    }
    fn bytes(out: &SolidDraft) -> usize {
        out.bytes()
    }
}

fn length(r: &Ring) -> f64 {
    geometry::edges(r)
        .map(|[a, b]| ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64))
        .sum()
}
// For a constant-width band, 2 * area / total boundary length
// is its exact spacing, including around the corners of a hole.
fn spacing(part: &Regions) -> i64 {
    let area = part.iter().map(|r| geometry::twice_area(r)).sum::<i128>();
    (area as f64 / part.iter().map(length).sum::<f64>()).round() as i64
}

impl Generate {
    // The first output index identifies a pass without a separate counter.
    // It stays an ID if seam trimming later drops a degenerate loop.
    fn stroke(
        &self,
        out: &mut SolidPaths,
        points: Ring,
        vertical: bool,
        spacing: i64,
        pass: usize,
    ) {
        if points.len() < 2 {
            return;
        }
        let pitch = self.line.pitch_um;
        let width_um = spacing
            .max(i64::from(self.nozzle_um) * 85 / 100)
            .max(pitch / 2)
            + self.line.width_um
            - pitch;
        out.paths.push(SolidPath {
            component: None,
            widths_um: Vec::new(),
            width_um,
            pass,
            vertical,
            monotonic: false,
            from_loop: points.first() == points.last(),
            floating: vec![false; points.len() - 1],
            points,
        });
    }

    pub(super) fn fill(&self, part: &Regions, vertical: bool, out: &mut SolidPaths) -> Result<()> {
        let pitch = self.line.pitch_um;
        let min_feature = (i64::from(self.nozzle_um) / 4).max(1);
        let mut pending = std::collections::VecDeque::from([part.clone()]);
        while let Some(part) = pending.pop_front() {
            let mut offsets = Insets::new(&part);
            // Splitting too early places two beads on top of each other.
            // A band must admit two minimum-width tracks before it splits.
            let min_bead = (i64::from(self.nozzle_um) * 85 / 100).clamp(1, pitch);
            let radius = (3 * pitch / 4).max(min_bead);
            let core = offsets.at(radius)?;
            if core.is_empty() {
                let width = spacing(&part);
                if width < min_feature {
                    continue;
                }
                if part.len() == 2 {
                    // Verify that the centre contour encloses the void and
                    // stays within the outer boundary before closing the loop.
                    let centre = Insets::new(&part[..1]).at((width + 1) / 2)?;
                    let mut hole = part[1].clone();
                    hole.reverse();
                    if centre.len() == 1
                        && geometry::difference(&centre, &part[..1])?.is_empty()
                        && geometry::difference(&[hole], &centre)?.is_empty()
                    {
                        self.loops(centre, width, vertical, out)?;
                        continue;
                    }
                }
                // A single centre stroke for each remaining thin strip.
                self.strip(&part, width, vertical, out)?;
                continue;
            }

            // A bridge rim can run into wider shell bands. Offsetting the
            // entire region by half a pitch would silently erase its narrow
            // returns. Separate those returns where the offset splits and
            // trace the outer boundary through the remaining material.
            let rings = offsets.at((pitch + 1) / 2)?;
            if part.len() > 1
                && rings.iter().filter(|r| geometry::twice_area(r) < 0).count() < part.len() - 1
            {
                // Keep one continuous outer bead if at most one side
                // can fit two pitches. Peel only that bead, so a wider
                // side can receive its own additional centre strokes.
                if part.len() == 2 && offsets.at(pitch)?.len() <= 1 {
                    let step = min_bead;
                    let mut outer = Insets::new(&part[..1]);
                    let centre = outer.at((step + 1) / 2)?;
                    let mut hole = part[1].clone();
                    hole.reverse();
                    if centre.len() == 1 && geometry::difference(&[hole], &centre)?.is_empty() {
                        self.loops(centre, step, vertical, out)?;
                        let rest = geometry::intersection(&part, &outer.at(step)?)?;
                        if rest == part {
                            return Err("Shell inset did not advance".into());
                        }
                        pending.extend(geometry::components(&rest));
                        continue;
                    }
                }
                let wide = geometry::intersection(&part, &Insets::new(&core).at(-radius)?)?;
                for strip in geometry::components(&geometry::difference(&part, &wide)?) {
                    let width = spacing(&strip);
                    if width < min_feature {
                        continue;
                    }
                    let pass = out.paths.len();
                    for edge in Insets::new(&part[..1]).at((width + 1) / 2)? {
                        for path in geometry::clip_contour(&edge, &strip)? {
                            let len: f64 = path.array_windows().map(|&[a, b]| distance(a, b)).sum();
                            if len >= min_feature as f64 {
                                self.stroke(out, path, vertical, width.min(pitch), pass);
                            }
                        }
                    }
                }
                if !wide.is_empty() && wide != part {
                    // The opened cores already fit a pair of lines.
                    self.loops(
                        Insets::new(&wide).at((pitch + 1) / 2)?,
                        pitch,
                        vertical,
                        out,
                    )?;
                    pending.extend(geometry::components(&Insets::new(&wide).at(pitch)?));
                    continue;
                }
            }
            self.loops(rings, pitch, vertical, out)?;
            let next = offsets.at(pitch)?;
            if next == part {
                return Err("Concentric inset did not advance".into());
            }
            pending.extend(geometry::components(&next));
        }
        Ok(())
    }

    // A long offset parallel to the sparse strands can run down the
    // middle of a gap. Prefer transverse solid lines if they shorten
    // the span across this entire island. Keep the one-pitch landing
    // band at the perimeter and single-bead rims out of this decision.
    fn cross_long_spans(
        &self,
        island: &Regions,
        unsupported: &Regions,
        strands: Option<&ConnectedInfill>,
        first: usize,
        out: &mut SolidPaths,
    ) -> Result<Strategy> {
        let mut longest = (2 * NARROW_RADIUS_UM) as f64;
        let mut across = None;
        for path in &out.paths[first..] {
            for &[a, b] in path.points.array_windows() {
                if distance(a, b) <= longest {
                    continue;
                }
                for [p, q] in geometry::inside(unsupported, [a, b])? {
                    if distance(p, q) <= longest {
                        continue;
                    }
                    let span = free_span([p, q], strands);
                    if span > longest {
                        longest = span;
                        across = Some((q[1] - p[1]).abs() < (q[0] - p[0]).abs());
                    }
                }
            }
        }
        let Some(vertical) = across else {
            return Ok(Strategy::Strip);
        };
        if Insets::new(island).at(self.line.pitch_um)?.is_empty() {
            return Ok(Strategy::Strip);
        }
        let lines = geometry::lines(island, vertical, self.line, geometry::Pattern::Solid)?;
        if lines.is_empty() || lines.iter().any(|&[a, b]| distance(a, b) >= longest) {
            return Ok(Strategy::Strip);
        }
        out.transverse_islands += 1;
        out.paths.truncate(first);
        for (i, mut segment) in lines.into_iter().enumerate() {
            if i % 2 == 1 {
                segment.reverse();
            }
            self.stroke(out, segment.to_vec(), true, self.line.pitch_um, first);
        }
        Ok(Strategy::Raster)
    }

    fn strip(
        &self,
        part: &Regions,
        width: i64,
        vertical: bool,
        out: &mut SolidPaths,
    ) -> Result<()> {
        let Some([a, b]) =
            geometry::edges(&part[0]).max_by_key(|&[a, b]| distance(a, b).round() as i64)
        else {
            return Ok(());
        };
        let angle = (((b[1] - a[1]) as f64)
            .atan2((b[0] - a[0]) as f64)
            .to_degrees()
            .round() as i32)
            .rem_euclid(180) as u16;
        let line = Line {
            width_um: self.line.width_um.max(width),
            ..self.line
        };
        let pass = out.paths.len();
        for [a, b] in geometry::angled_lines(part, angle, line)? {
            if distance(a, b) >= f64::from(self.nozzle_um) * 0.25 {
                self.stroke(
                    out,
                    vec![a, b],
                    vertical,
                    width.min(3 * self.line.pitch_um / 2),
                    pass,
                );
            }
        }
        Ok(())
    }

    fn loops(
        &self,
        rings: Regions,
        width: i64,
        vertical: bool,
        out: &mut SolidPaths,
    ) -> Result<()> {
        // Use the existing winding and intersection guards to suppress
        // offset tessellation below a tenth of the minimum feature size.
        for mut points in crate::resolution::simplify_contours(rings, width, self.nozzle_um / 40)? {
            points.push(points[0]);
            self.stroke(out, points, vertical, width, out.paths.len());
        }
        Ok(())
    }
}

// FillFloatingConcentric also excludes the actual sparse strands from
// the unsupported area. Intersect the centreline with their round-ended
// footprints, so a strand under the span need not force transverse fill.
fn free_span(segment: crate::Segment, strands: Option<&ConnectedInfill>) -> f64 {
    use crate::overhang::support::{Axis, union};
    let axis = Axis::new(segment);
    let Some(strands) = strands else {
        return axis.length;
    };
    let radius = strands.width_um as f64 * 0.5;
    let mut spans: Vec<_> = strands
        .segments()
        .filter_map(|s| axis.interval(s, radius))
        .collect();
    union(&mut spans);
    let mut previous = 0.;
    let mut longest = 0_f64;
    for interval in spans {
        longest = longest.max(interval.start - previous);
        previous = interval.end;
    }
    longest.max(axis.length - previous)
}

impl SolidPaths {
    /// Only a segment longer than the narrow diameter can trigger
    /// transverse fill. Short tracks do not read previous sparse paths.
    pub(super) fn may_span_sparse(&self) -> bool {
        self.paths.iter().any(|p| {
            p.points
                .array_windows()
                .any(|&[a, b]| distance(a, b) > (2 * NARROW_RADIUS_UM) as f64)
        })
    }
}
fn distance(a: crate::Point, b: crate::Point) -> f64 {
    ((a[0] - b[0]) as f64).hypot((a[1] - b[1]) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_rows_share_a_pass_only_within_one_strip() {
        let g = Generate {
            line: Line {
                width_um: 420,
                pitch_um: 377,
            },
            fitted: false,
            nozzle_um: 400,
        };
        let mut out = SolidPaths::default();
        for x in [0, 30000] {
            let strip = vec![vec![
                [x, 0],
                [x + 20000, 0],
                [x + 20000, 10000],
                [x + 19600, 10000],
                [x + 19600, 400],
                [x + 400, 400],
                [x + 400, 10000],
                [x, 10000],
            ]];
            let first = out.paths.len();
            g.fill(&strip, true, &mut out).unwrap();
            let strokes = &out.paths[first..];
            assert!(strokes.len() > 40);
            assert!(
                strokes
                    .iter()
                    .all(|p| !p.from_loop && p.pass == strokes[0].pass)
            );
        }
        assert_ne!(out.paths[0].pass, out.paths.last().unwrap().pass);
    }

    #[test]
    fn long_shell_over_a_sparse_gap_can_use_short_transverse_spans() {
        let g = Generate {
            line: Line {
                width_um: 420,
                pitch_um: 377,
            },
            fitted: false,
            nozzle_um: 400,
        };
        let band = vec![vec![[0, 0], [1800, 0], [1800, 21000], [0, 21000]]];
        let mut out = SolidPaths::default();
        g.fill(&band, true, &mut out).unwrap();
        let original = out.clone();
        let short = vec![vec![[0, 0], [1800, 0], [1800, 4000], [0, 4000]]];
        g.cross_long_spans(&band, &short, None, 0, &mut out)
            .unwrap();
        assert_eq!(out, original);
        let crossings = ConnectedInfill {
            width_um: 400,
            chains: (1..=4)
                .map(|i| vec![[0, 4500 * i], [1800, 4500 * i]])
                .collect(),
            turns: 0,
        };
        g.cross_long_spans(&band, &band, Some(&crossings), 0, &mut out)
            .unwrap();
        assert_eq!(out, original);
        g.cross_long_spans(&band, &band, None, 0, &mut out).unwrap();
        assert_eq!(out.transverse_islands, 1);
        assert!(out.paths.len() > 50);
        let pass = out.paths[0].pass;
        for p in out.paths {
            assert_eq!(p.pass, pass);
            assert!(p.vertical && !p.from_loop);
            assert_eq!(p.points[0][1], p.points[1][1]);
            assert_eq!((p.points[0][0] - p.points[1][0]).abs(), 1800);
        }
    }
}
