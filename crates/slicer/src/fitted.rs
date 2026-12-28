// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillBase.cpp 143–153 and Flow.cpp
//! 142–168, 217–244. Fitting preserves the gap between strands. Keep
//! the pitch used by the raster separate from the snapped XY footprint.
use crate::{
    BeadShape, Branch, BridgeFit, Fill, InfillPaths, LocalOrder, LocalPath, Move, MoveKind,
    PrintPlan, Schedule, SolidDraft, SolidPaths, bead::Line, bridge::ExternalFlow,
    native::{Start, Strand},
};
use pipeline::{Artifact, LayerPort, Port, Result};
use studio::extrusion::Role;

#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
pub(crate) struct RowFit {
    pub nominal: Line,
    pub spacing_nm: i64,
}

impl RowFit {
    fn width_nm(self) -> i64 {
        self.spacing_nm + (self.nominal.width_um - self.nominal.pitch_um) * 1000
    }

    fn supported(self, shape: BeadShape, height_um: u32) -> Result<Dimensions> {
        if self.spacing_nm <= 0 || height_um == 0 {
            return Err("Fitted extrusion requires positive spacing and height".into());
        }
        let pitch = self.spacing_nm as f64 / 1e6;
        if shape == BeadShape::Rectangular {
            return Ok(Dimensions {
                width: pitch,
                height: f64::from(height_um) / 1000.,
            });
        }
        // Studio stores Flow's three lengths as floats. The base spacing
        // is computed before grid snapping, even for an unchanged pitch.
        let base = self.nominal.width_um as f32 / 1000.;
        let height = height_um as f32 / 1000.;
        let spacing = self.nominal.rounded_spacing_mm(height_um);
        let width = base + (pitch as f32 - spacing);
        if width < height {
            return Err("Rounded fitted width must be at least the layer height".into());
        }
        Ok(Dimensions {
            width: width.into(),
            height: height.into(),
        })
    }
}

/// Millimetres at the point of deposition. Only the diameter matters
/// for a cylindrical strand.
#[derive(Clone, Copy)]
pub(crate) struct Dimensions {
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Hash)]
pub(crate) struct Run {
    role: Fill,
    segments: usize,
    fit: Option<RowFit>,
}
type Runs = Vec<Run>;

/// Where the cross-sections of deposits come from.
#[derive(Hash)]
pub(crate) enum Fits {
    /// Widths of fitted rows; other widths are those of the moves.
    Rows(Runs),
    /// The material of each deposit.
    Exact(Vec<Strand>),
}
impl Fits {
    /// How the nozzle gets to each deposit and what that is, if Studio says so.
    pub fn starts(&self) -> Vec<(Start, Role)> {
        match self {
            Self::Rows(_) => Vec::new(),
            Self::Exact(strands) => strands.iter().map(|strand| (strand.start, strand.role)).collect(),
        }
    }

    /// How many deposits are walls over air, if Studio says so.
    pub fn overhangs(&self) -> Option<usize> {
        match self {
            Self::Rows(_) => None,
            Self::Exact(strands) => Some(strands.iter().filter(|strand| strand.is_overhang()).count()),
        }
    }
}
pub(crate) type FlowGeometry = (Artifact<PrintPlan>, Artifact<Option<Fits>>);

fn lookup(draft: Option<&SolidDraft>, pass: usize) -> Option<RowFit> {
    let fits = &draft?.fits;
    let index = fits.binary_search_by_key(&pass, |&(id, _)| id).ok()?;
    Some(fits[index].1)
}

// Include nominal runs too. These can be interleaved with fitted ones.
// A shell edge has its own MoveKind and never consumes a solid-row fit.
fn solids(paths: &SolidPaths, draft: Option<&SolidDraft>) -> Runs {
    paths
        .paths
        .iter()
        .map(|p| Run {
            role: Fill::Solid,
            segments: if p.vertical {
                0
            } else {
                p.floating.iter().filter(|&&f| !f).count()
            },
            fit: lookup(draft, p.pass),
        })
        .collect()
}

fn bottoms(paths: &InfillPaths, draft: Option<&SolidDraft>) -> Runs {
    if paths.runs.is_empty() {
        return vec![
            Run {
                role: Fill::Bottom,
                segments: 1,
                fit: None
            };
            paths.segments.len()
        ];
    }
    paths
        .runs
        .iter()
        .enumerate()
        .map(|(i, r)| Run {
            role: Fill::Bottom,
            segments: paths.run(i).0.len(),
            fit: lookup(draft, r.pass),
        })
        .collect()
}

fn ordered(
    order: &LocalOrder,
    solid: &[Run],
    bottom: &[Run],
    internal: &[BridgeFit],
    external: &[BridgeFit],
) -> Runs {
    order
        .iter()
        .filter_map(|&path| {
            let LocalPath::Line { fill, index, .. } = path else {
                return None;
            };
            let bridge = match fill {
                Fill::Solid => return Some(solid[index]),
                Fill::Bottom => return Some(bottom[index]),
                Fill::InternalBridge => internal[index],
                Fill::Bridge => external[index],
                _ => return None,
            };
            Some(Run {
                role: fill,
                segments: bridge.segments,
                fit: Some(RowFit {
                    nominal: bridge.nominal,
                    spacing_nm: bridge.spacing_nm(),
                }),
            })
        })
        .filter(|run| run.segments > 0)
        .collect()
}

// The selected order may differ from the initial local order. Fit indices
// are local to their object, physical layer and fill role until this gather.
pub(crate) fn build(
    branches: &[Branch],
    orders: &[LayerPort<LocalOrder>],
    schedule: &Port<Schedule>,
) -> Port<Option<Fits>> {
    let strands: Option<Vec<_>> = branches.iter().map(|b| b.strands.as_ref()).collect();
    if let Some(strands) = strands.filter(|s| !s.is_empty()) {
        return Port::gather(strands.into_iter().map(LayerPort::all).collect())
            .zip(schedule)
            .derive("Scheduled volumes", |(stacks, visits)| {
                let layers = visits.iter().map(|v| &stacks[v.slot][v.layer.0]);
                Some(Fits::Exact(layers.flat_map(|layer| layer.iter().copied()).collect()))
            });
    }
    // When row fitting is disabled the plan already has every dimension.
    // Avoid pulling any path/order dependencies into the simple graph.
    if branches
        .iter()
        .all(|b| b.bridges.is_none() && b.solids.draft.is_none() && b.bottom_draft.is_none())
    {
        return Port::source("No fitted rows", Artifact::new(None));
    }
    let fits = branches
        .iter()
        .zip(orders)
        .map(|(b, order)| {
            let paths = &b.solids.marked;
            let solid = match &b.solids.draft {
                Some(d) => paths
                    .zip(d)
                    .derive("Solid fits", |(p, d)| solids(p, Some(d))),
                None => paths.derive("Solid segments", |p| solids(p, None)),
            };
            let paths = &b.bottom_skin;
            let bottom = match &b.bottom_draft {
                Some(d) => paths
                    .zip(d)
                    .derive("Bottom fits", |(p, d)| bottoms(p, Some(d))),
                None => paths.derive("Bottom segments", |p| bottoms(p, None)),
            };
            let rows = solid.zip(&bottom).zip(order);
            if let Some(bridge) = &b.bridges {
                let internal = bridge.internal.select("Internal fits", |p| &p.fits);
                let external = bridge.external.select("Air fits", |p| &p.fits);
                rows.zip(&internal.zip(&external))
                    .derive("Ordered fits", |(rows, bridges)| {
                        let (paths, order) = &**rows;
                        ordered(order, &paths.0, &paths.1, &bridges.0, &bridges.1)
                    })
                    .all()
            } else {
                rows.derive("Ordered fits", |(paths, order)| {
                    ordered(order, &paths.0, &paths.1, &[], &[])
                })
                .all()
            }
        })
        .collect();
    Port::gather(fits)
        .zip(schedule)
        .derive("Scheduled fits", |(stacks, visits)| {
            let rows = visits.iter().flat_map(|v| stacks[v.slot][v.layer.0].iter().copied());
            Some(Fits::Rows(rows.collect()))
        })
}

fn deposits(runs: &Runs) -> impl Iterator<Item = (Fill, Option<RowFit>)> + '_ {
    runs.iter()
        .flat_map(|r| std::iter::repeat_n((r.role, r.fit), r.segments))
}

/// The cross-section of one deposit.
pub(crate) enum Section {
    /// Measured on the bead, whose size differs from the move if it was fitted.
    Bead(Option<Dimensions>),
    Exact(Strand),
}

/// Follows the moves of a plan.
pub(crate) struct Sections<'a> {
    rows: Option<Box<dyn Iterator<Item = (Fill, Option<RowFit>)> + 'a>>,
    strands: Option<std::slice::Iter<'a, Strand>>,
}

impl<'a> Sections<'a> {
    pub fn new(fits: &'a Option<Fits>) -> Self {
        let (mut rows, mut strands) = (None, None);
        match fits {
            Some(Fits::Rows(runs)) => rows = Some(Box::new(deposits(runs)) as Box<_>),
            Some(Fits::Exact(all)) => strands = Some(all.iter()),
            None => {}
        }
        Self { rows, strands }
    }

    pub fn next(&mut self, m: &Move, shape: BeadShape, air: ExternalFlow) -> Result<Section> {
        match &mut self.strands {
            Some(strands) if m.kind != MoveKind::Travel => {
                Ok(Section::Exact(*strands.next().ok_or("Missing extruded volume")?))
            }
            Some(_) => Ok(Section::Bead(None)),
            None => dimensions(&mut self.rows, m, shape, air).map(Section::Bead),
        }
    }

    pub fn is_finished(&mut self) -> bool {
        let rows = self.rows.as_mut().is_none_or(|rows| rows.next().is_none());
        rows && self.strands.as_mut().is_none_or(|strands| strands.next().is_none())
    }
}

fn dimensions(
    rows: &mut Option<impl Iterator<Item = (Fill, Option<RowFit>)>>,
    m: &Move,
    shape: BeadShape,
    air: ExternalFlow,
) -> Result<Option<Dimensions>> {
    let MoveKind::Line(role @ (Fill::Solid | Fill::Bottom | Fill::InternalBridge | Fill::Bridge)) =
        m.kind
    else {
        return Ok(None);
    };
    let Some(rows) = rows else {
        return match role {
            Fill::InternalBridge | Fill::Bridge => Err("Missing bridge fits".into()),
            _ => Ok(None),
        };
    };
    let Some((expected, fit)) = rows.next() else {
        return Err("Missing extrusion fit".into());
    };
    if expected != role {
        return Err("Extrusion fit does not match move role".into());
    }
    let Some(fit) = fit else {
        if matches!(role, Fill::InternalBridge | Fill::Bridge) {
            return Err("Missing fitted bridge width".into());
        }
        return Ok(None);
    };
    let width = fit.width_nm();
    if width <= 0 || (width + 500) / 1000 != m.width_um {
        return Err("Fitted width does not match extrusion move".into());
    }
    if role == Fill::InternalBridge || (role == Fill::Bridge && matches!(air, ExternalFlow::Round))
    {
        let diameter = width as f64 / 1e6;
        return Ok(Some(Dimensions {
            width: diameter,
            height: diameter,
        }));
    }
    fit.supported(shape, m.height_um).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LayerId, machine::Deposition};
    use pipeline::Stage;

    const LINE: Line = Line {
        width_um: 420,
        pitch_um: 377,
    };

    fn movement(role: Fill, width_um: i64) -> Move {
        Move {
            to: [1000, 0, 200],
            kind: MoveKind::Line(role),
            width_um,
            height_um: 200,
            object: mesh::ObjectId(1),
            layer: LayerId(0),
        }
    }

    fn extrusion(m: Move, runs: Runs) -> Result<crate::machine::ExtrusionPlan> {
        let plan = PrintPlan {
            start: Some([0, 0, 200]),
            moves: vec![m],
            ..Default::default()
        };
        Deposition {
            shape: BeadShape::Rounded,
            external: ExternalFlow::Thin(1000),
            multiplier_bp: 10_000,
        }
        .run(&(Artifact::new(plan), Artifact::new(Some(Fits::Rows(runs)))))
    }

    #[test]
    fn supported_flow_uses_pitch_before_public_width_snaps() {
        // Tagged Flow::with_spacing().mm3_per_mm() for a 0.42 × 0.2 bead.
        // The last reconstructed width is 424.44038 µm although its XY
        // width snaps to 425. The first two share one public width.
        for (span, pitch, width, area) in [
            (8000, 380_950, 424, 0.07619000226259232),
            (8005, 381_190, 424, 0.0762380063533783),
            (8012, 381_520, 425, 0.07630400359630585),
        ] {
            let (line, spacing_nm) = LINE.fit(span);
            assert_eq!((spacing_nm, line.width_um), (pitch, width));
            let fit = RowFit {
                nominal: LINE,
                spacing_nm,
            };
            for role in [Fill::Solid, Fill::Bottom, Fill::Bridge] {
                let runs = vec![Run {
                    role,
                    segments: 1,
                    fit: Some(fit),
                }];
                let out = extrusion(movement(role, width), runs).unwrap();
                assert_eq!(out.demand[0].area_mm2, area);
                assert_eq!(out.deposits[0].volume_mm3, area);
            }
        }
    }

    #[test]
    fn fits_follow_role_and_chain_identity_through_reordering_and_reversal() {
        let line = |fill, index| LocalPath::Line {
            fill,
            index,
            reverse: true,
        };
        let order = vec![
            line(Fill::InternalBridge, 1),
            line(Fill::Solid, 2),
            line(Fill::Solid, 1),
            line(Fill::Bridge, 0),
            line(Fill::Sparse, 0),
            line(Fill::Solid, 0),
            line(Fill::Bottom, 0),
            line(Fill::Bottom, 1),
            line(Fill::InternalBridge, 0),
        ];
        let round = |width_nm, segments| BridgeFit {
            nominal: Line {
                width_um: 400,
                pitch_um: 450,
            },
            width_nm,
            segments,
        };
        let internal = [round(410_130, 1), round(409_980, 2)];
        let air = [BridgeFit {
            nominal: LINE,
            width_nm: 423_950,
            segments: 1,
        }];
        let mut draft = SolidDraft::default();
        draft.fits.push((
            7,
            RowFit {
                nominal: LINE,
                spacing_nm: 381_190,
            },
        ));
        // A non-fitted component and a shell were reordered in front
        // of a surviving chain of pass 7. Both bottom runs share pass 7.
        let path = crate::SolidPath {
            points: vec![[0, 0], [1000, 0], [1000, 500]],
            widths_um: vec![421, 424],
            width_um: 424,
            component: None,
            pass: 99,
            vertical: false,
            monotonic: false,
            from_loop: false,
            floating: vec![false, false],
        };
        let mut shell = path.clone();
        shell.vertical = true;
        shell.floating[0] = true;
        let fitted = crate::SolidPath {
            points: vec![[0, 0], [1000, 0]],
            widths_um: vec![],
            pass: 7,
            floating: vec![false],
            ..path.clone()
        };
        let solid = solids(
            &SolidPaths {
                paths: vec![fitted, path, shell],
                ..Default::default()
            },
            Some(&draft),
        );
        let bottom = bottoms(
            &InfillPaths {
                runs: (1..=2)
                    .map(|end| crate::SkinRun {
                        pass: 7,
                        end,
                        width_um: 424,
                    })
                    .collect(),
                width_um: 420,
                segments: vec![[[0, 0], [1000, 0]], [[0, 381], [1000, 381]]],
            },
            Some(&draft),
        );
        let all = ordered(&order, &solid, &bottom, &internal, &air);
        assert_eq!(
            deposits(&all)
                .map(|(_, f)| f.map(RowFit::width_nm))
                .collect::<Vec<_>>(),
            [
                Some(409_980),
                Some(409_980),
                None,
                None,
                Some(423_950),
                Some(424_190),
                Some(424_190),
                Some(424_190),
                Some(410_130)
            ]
        );
    }

    #[test]
    fn stale_role_count_and_snapped_width_fail_closed() {
        let run = Run {
            role: Fill::Bottom,
            segments: 1,
            fit: Some(RowFit {
                nominal: LINE,
                spacing_nm: 381_520,
            }),
        };
        let m = || movement(Fill::Bottom, 425);
        assert!(extrusion(m(), vec![]).is_err());
        assert!(extrusion(m(), vec![run, run]).is_err());
        assert!(extrusion(movement(Fill::Solid, 425), vec![run]).is_err());
        assert!(extrusion(movement(Fill::Bottom, 424), vec![run]).is_err());
    }
}
