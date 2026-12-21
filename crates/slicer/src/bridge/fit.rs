// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, FillBase.cpp 143–153 and Flow.cpp
//! 160–168, 235–244. Fitting preserves the gap between round strands.
//! Carry the resulting diameter separately from the integer XY footprints
//! used for landing, routing and travel.
use crate::{Branch, Fill, LocalOrder, LocalPath, Move, MoveKind, PrintPlan, Schedule};
use pipeline::{Artifact, LayerPort, Port, Result};

/// One fitted width per connected chain in BridgePaths::lines. Trimming
/// a free end and reversing a chain both preserve its fit.
#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq)]
pub struct BridgeFit {
    pub width_nm: i64,
    pub segments: usize,
}

type Runs = Vec<(Fill, BridgeFit)>;
pub(crate) type FlowGeometry = (Artifact<PrintPlan>, Artifact<Runs>);

fn ordered(order: &LocalOrder, internal: &[BridgeFit], external: Option<&[BridgeFit]>) -> Runs {
    order
        .iter()
        .filter_map(|&path| {
            let LocalPath::Line { fill, index, .. } = path else {
                return None;
            };
            let fits = match fill {
                Fill::InternalBridge => internal,
                Fill::Bridge => external?,
                _ => return None,
            };
            Some((fill, fits[index]))
        })
        .collect()
}

// The selected order may differ from the initial local order. Fit indices
// are local to their object, physical layer and fill role until this gather.
pub(crate) fn build(
    branches: &[Branch],
    orders: &[LayerPort<LocalOrder>],
    schedule: &Port<Schedule>,
    air: super::ExternalFlow,
) -> Port<Runs> {
    if branches.iter().all(|b| b.bridges.is_none()) {
        return Port::source("No bridge fits", Artifact::default());
    }
    let fits = branches
        .iter()
        .zip(orders)
        .map(|(branch, order)| {
            let Some(bridge) = &branch.bridges else {
                return order.context("No bridge fits", |_, _| Runs::new()).all();
            };
            let internal = bridge.internal.select("Internal fits", |p| &p.fits);
            if matches!(air, super::ExternalFlow::Round) {
                let external = bridge.external.select("Air fits", |p| &p.fits);
                internal
                    .zip(&external)
                    .zip(order)
                    .derive("Ordered bridge fits", |(fits, order)| {
                        ordered(order, &fits.0, Some(&fits.1))
                    })
                    .all()
            } else {
                internal
                    .zip(order)
                    .derive("Ordered internal bridge fits", |(fits, order)| {
                        ordered(order, fits, None)
                    })
                    .all()
            }
        })
        .collect();
    Port::gather(fits)
        .zip(schedule)
        .derive("Scheduled bridge fits", |(stacks, visits)| {
            visits
                .iter()
                .flat_map(|v| stacks[v.slot][v.layer.0].iter().copied())
                .collect()
        })
}

/// Resolve one precise width per bridge deposit in print order. Catch a
/// missing, reordered or mismatched run before using it for volume.
pub(crate) fn widths(runs: &Runs) -> impl Iterator<Item = (Fill, i64)> + '_ {
    runs.iter()
        .flat_map(|&(role, fit)| std::iter::repeat_n((role, fit.width_nm), fit.segments))
}

pub(crate) fn diameter_nm(
    widths: &mut impl Iterator<Item = (Fill, i64)>,
    m: &Move,
    air: super::ExternalFlow,
) -> Result<Option<i64>> {
    match (m.kind, air) {
        (MoveKind::Line(Fill::InternalBridge), _)
        | (MoveKind::Line(Fill::Bridge), super::ExternalFlow::Round) => (),
        _ => return Ok(None),
    }
    let Some((role, width)) = widths.next() else {
        return Err("Missing bridge width".into());
    };
    if m.kind != MoveKind::Line(role) || width <= 0 || (width + 500) / 1000 != m.width_um {
        return Err("Fitted width does not match bridge move".into());
    }
    Ok(Some(width))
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
        line(Fill::Bridge, 0),
        line(Fill::Sparse, 0),
        line(Fill::InternalBridge, 0),
    ];
    let internal = [
        BridgeFit {
            width_nm: 410_130,
            segments: 1,
        },
        BridgeFit {
            width_nm: 409_980,
            segments: 2,
        },
    ];
    let air = [BridgeFit {
        width_nm: 410_350,
        segments: 1,
    }];
    let all = ordered(&order, &internal, Some(&air));
    assert_eq!(
        widths(&all).map(|p| p.1).collect::<Vec<_>>(),
        [409_980, 409_980, 410_350, 410_130]
    );
    let thick_only = ordered(&order, &internal, None);
    assert_eq!(
        widths(&thick_only).map(|p| p.1).collect::<Vec<_>>(),
        [409_980, 409_980, 410_130]
    );
}
