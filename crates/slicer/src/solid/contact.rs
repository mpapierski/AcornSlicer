// SPDX-License-Identifier: AGPL-3.0-only
//! Bambu Studio v02.09.02.62, PrintObject::bridge_over_infill and
//! Fill.cpp:589–603. Floating classification tests a sub-micrometre
//! intersection with the lower internal region after subtracting bridges.
//! The printed sparse mask and bridge history remain separate outputs.

use crate::{
    BridgeAreas, FillAreas, Regions, ShellPartition,
    geometry::{FinePolygons, FineRegions},
    shell::ShellCut,
};
use pipeline::{Artifact, LayerPort, Result, Stage};

type Contact = Option<Artifact<FineRegions>>;

#[derive(Hash)]
struct Cut {
    shell: Artifact<ShellCut>,
    sparse: Artifact<Regions>,
    span: Artifact<Regions>,
}

#[derive(Hash)]
struct Residual;

impl Stage for Residual {
    type Input = (Contact, Option<Cut>);
    type Output = Contact;
    const NAME: &'static str = "Sparse contact before rims";

    fn settings(&self) -> String {
        "Complete shell components · 10 nm bridge subtraction".into()
    }

    fn run(&self, (fallback, cut): &Self::Input) -> Result<Contact> {
        let Some(cut) = cut else {
            return Ok(fallback.clone());
        };
        let domain = cut.shell.domain.polygons();
        let lower = domain.difference(&cut.shell.stencil.polygons())?.grid();
        // Faces may have promoted entire pockets. A later trim, a missing
        // hole or a split makes the original boundary ambiguous.
        let Some(kept) = lower.whole_components(&cut.sparse)? else {
            return Ok(fallback.clone());
        };
        let remaining = kept.polygons().difference(&FinePolygons::new(&cut.span))?;
        Ok(Some(Artifact::new(remaining.grid())))
    }

    fn bytes(out: &Contact) -> usize {
        out.as_ref().map_or(0, |p| p.bytes())
    }
}

pub(super) fn build(
    areas: &LayerPort<BridgeAreas>,
    faces: &LayerPort<FillAreas>,
    shell: Option<&LayerPort<ShellPartition>>,
) -> LayerPort<Contact> {
    let Some(shell) = shell else {
        return areas.derive("Residual sparse contact", |a| a.sparse_contact.clone());
    };
    let sources = shell.zip(faces).derive("Shell contact boundary", |(s, f)| {
        let cut = s.sparse_cut.as_ref()?;
        (!f.sparse.is_empty()).then(|| (cut.clone(), f.sparse.clone()))
    });
    areas
        .zip(&sources)
        .derive("Sparse contact inputs", |(a, source)| {
            // Use the pre-ownership cutter. Air masks have their own bank
            // geometry and keep the original ordered subtraction.
            let cut = source
                .as_ref()
                .filter(|_| {
                    a.sparse_contact.is_some()
                        && !a.internal_cut.is_empty()
                        && a.external_surfaces.is_empty()
                        && a.external.is_empty()
                        && a.internal.fingerprint() == a.internal_cut.fingerprint()
                })
                .map(|(shell, sparse)| Cut {
                    shell: shell.clone(),
                    sparse: sparse.clone(),
                    span: a.internal_cut.clone(),
                });
            (a.sparse_contact.clone(), cut)
        })
        .map(Residual)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BridgeDirection, BridgeSurface, geometry::BandContact, solid::BridgeRims};
    use pipeline::{Engine, LayerId, LayerSchedule, LayerStack, Port};
    use std::{hash::Hash, sync::atomic::AtomicBool};

    fn rect(x: i64, end: i64) -> Regions {
        vec![vec![[x, 0], [end, 0], [end, 1000], [x, 1000]]]
    }

    fn cut(offset: i64) -> Cut {
        let stencil = FinePolygons::new(&rect(1000, 3500))
            .project(|[x, y]| [x + offset, y])
            .grid();
        Cut {
            shell: Artifact::new(ShellCut {
                domain: Artifact::new(FineRegions::from_regions(&rect(0, 3000))),
                stencil,
            }),
            sparse: Artifact::new(rect(0, 1000)),
            span: Artifact::new(rect(0, 1000)),
        }
    }

    #[test]
    fn projected_sparse_can_hide_contact_but_cannot_bridge_a_gap() {
        for offset in [-40, 0, 40] {
            let input = cut(offset);
            let projected = input
                .shell
                .domain
                .polygons()
                .difference(&input.shell.stencil.polygons())
                .unwrap()
                .into_regions()
                .unwrap();
            assert_eq!(projected, *input.sparse);
            let contact = Residual
                .run(&(Some(Artifact::default()), Some(input)))
                .unwrap()
                .unwrap();
            let mask = BandContact::from_grid(&contact);
            assert_eq!(mask.touches(&rect(1000, 2000)).unwrap(), offset > 0);
            assert!(!mask.touches(&rect(1001, 2000)).unwrap());
        }
    }

    #[test]
    fn a_new_hole_or_trim_preserves_the_existing_residual() {
        let fallback = Artifact::new(FineRegions::from_regions(&rect(100, 800)));
        let mut hole = vec![[300, 300], [600, 300], [600, 600], [300, 600]];
        hole.reverse();
        let mut punched = rect(0, 1000);
        punched.push(hole);
        for area in [rect(0, 998), punched] {
            let mut input = cut(40);
            input.sparse = Artifact::new(area);
            let contact = Residual
                .run(&(Some(fallback.clone()), Some(input)))
                .unwrap()
                .unwrap();
            assert_eq!(contact.fingerprint(), fallback.fingerprint());
        }
    }

    fn layers<T: Hash + Send + Sync + 'static>(base: T, above: Option<T>) -> LayerPort<T> {
        let schedule = LayerSchedule::new(vec![200, 400]).unwrap();
        let base = Artifact::new(base);
        let upper = above.map(Artifact::new).unwrap_or_else(|| base.clone());
        let stack = LayerStack::new(schedule, vec![base, upper]).unwrap();
        Port::source("Layers", Artifact::new(stack)).layers()
    }

    fn graph(offset: i64, edit: fn(&mut BridgeAreas)) -> LayerPort<BridgeRims> {
        let Cut { shell, sparse, .. } = cut(offset);
        let faces = FillAreas {
            sparse: sparse.clone(),
            internal: Some(Artifact::new(rect(1000, 3000))),
            top: Artifact::default(),
            bottom: Artifact::default(),
        };
        let partition = ShellPartition {
            fine_walls: true,
            sparse_cut: Some(shell),
            added: Artifact::new(rect(1000, 3000)),
            sparse,
        };
        let mut base = BridgeAreas::default();
        base.internal_cut = Artifact::new(rect(0, 500));
        base.internal = base.internal_cut.clone();
        base.sparse = Artifact::new(rect(500, 1000));
        base.sparse_contact = Some(Artifact::new(FineRegions::from_regions(&base.sparse)));
        edit(&mut base);
        // The next bridge reserves a rim away from the contact probe at x = 1000.
        let mut above = BridgeAreas::default();
        above.rim_spans = Artifact::new(vec![FineRegions::from_regions(&rect(500, 750))]);
        crate::solid::rims(
            &layers(base, Some(above)),
            &layers(faces, None),
            Some(&layers(partition, None)),
            377,
            Default::default(),
        )
    }

    #[test]
    fn fine_edits_change_only_contact_and_restore_warm_rims() {
        let engine = Engine::new(1 << 20);
        let mut printed = None;
        for (shift, misses) in [(-40, 1), (40, 1), (-40, 0)] {
            let rims = graph(shift, |_| {});
            let run = engine
                .evaluate(&rims.at(LayerId(0)), &AtomicBool::new(false))
                .unwrap();
            assert_eq!(run.stats(&rims.node).computed, misses);
            let out = &run.value;
            assert!(!out.rim.is_empty() && !out.sparse.is_empty());
            let masks = (out.rim.fingerprint(), out.sparse.fingerprint());
            assert_eq!(masks, *printed.get_or_insert(masks));
            let contact = BandContact::from_grid(out.sparse_contact.as_ref().unwrap());
            assert_eq!(contact.touches(&rect(1000, 2000)).unwrap(), shift > 0);
        }
    }

    #[test]
    fn air_and_reassigned_banks_keep_the_original_contact() {
        let engine = Engine::new(1 << 20);
        let contact = |shift, edit| {
            let rims = graph(shift, edit);
            let run = engine
                .evaluate(&rims.at(LayerId(0)), &AtomicBool::new(false))
                .unwrap();
            run.value.sparse_contact.as_ref().unwrap().fingerprint()
        };
        let original = contact(0, |_| {});
        assert_ne!(contact(-40, |_| {}), original);
        assert_eq!(
            contact(-40, |a| a.external = Artifact::new(rect(1500, 1700))),
            original
        );
        assert_eq!(
            contact(-40, |a| a.internal = Artifact::new(rect(0, 600))),
            original
        );
        // Ownership keeps the air group even when all of its area was claimed.
        let claimed = contact(-40, |a| {
            a.external_surfaces = Artifact::new(vec![BridgeSurface {
                area: Artifact::default(),
                detail: None,
                direction: BridgeDirection(0),
                reverse_sweep: false,
            }]);
        });
        assert_eq!(claimed, original);
    }
}
