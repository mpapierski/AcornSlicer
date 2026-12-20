use super::*;
use crate::area_mm2;
use pipeline::{Engine, LayerId};
use std::sync::atomic::AtomicBool;

const HEADER: &str =
    "G90\nM83\nG1 X0 Y0 Z.2\n; CHANGE_LAYER\n; Z_HEIGHT: .2\n; FEATURE: Wall\n; LINE_WIDTH: .4\n";
const END: &str = "\n; FEATURE: Custom\nG1 X100 E10\n";
const LINE: &str = "G1 X10 E1";

fn listing(body: &str) -> String {
    format!("{HEADER}{body}{END}")
}

fn single(a: &str, b: &str) -> Artifact<Differences> {
    let c = Comparison::new(listing(a), listing(b));
    Engine::new(1 << 20)
        .evaluate(&c.differences.at(LayerId(0)), &AtomicBool::new(false))
        .unwrap()
        .value
}

#[test]
fn matching_material_with_different_feature_labels() {
    let delta = single(LINE, "; FEATURE: Skin\nG1 X10 E1");
    assert!(delta.all.only_ours.is_empty() && delta.all.only_reference.is_empty());
    assert_eq!(delta.roles["Wall"].only_ours, delta.all.shared);
    assert_eq!(delta.roles["Skin"].only_reference, delta.all.shared);
    assert_eq!(delta.different_roles, delta.all.shared);
    assert!(delta.roles["Skin"].shared.is_empty());
    let expected = 10. * 0.4 + std::f64::consts::PI * 0.2 * 0.2;
    assert!((area_mm2(&delta.all.shared) - expected).abs() < 0.002);
}

#[test]
fn overlapping_roles_and_repeated_passes_count_once_but_keep_their_filament() {
    let body = "G1 X10 E1\nG1 X0 E1\n; FEATURE: Skin\nG1 X10 E1";
    let c = Comparison::new(listing(body), listing(LINE));
    let run = Engine::new(1 << 20)
        .evaluate(&c.differences.all(), &AtomicBool::new(false))
        .unwrap();
    let delta = &run.value[0];
    assert!(delta.all.only_ours.is_empty() && delta.all.only_reference.is_empty());
    assert_eq!(delta.roles["Skin"].only_ours, delta.all.shared);
    assert!(delta.different_roles.is_empty());
    let used = &run
        .layer_output(&c.ours.deposits, LayerId(0))
        .unwrap()
        .roles;
    assert_eq!(used["Wall"].filament_nm, 2_000_000);
    assert_eq!(used["Skin"].filament_nm, 1_000_000);
}

#[test]
fn width_and_position_change_coverage_in_both_directions() {
    let wider = single("; LINE_WIDTH: .6\nG1 X10 E1", LINE);
    assert!(wider.all.only_reference.is_empty());
    assert!(area_mm2(&wider.all.only_ours) > 2.);
    let offset = "G0 Y.1\nG1 X10 E1";
    let a = single(offset, LINE);
    let b = single(LINE, offset);
    assert_eq!(a.all.only_reference, b.all.only_ours);
    assert_eq!(a.all.only_ours, b.all.only_reference);
    assert!(area_mm2(&a.all.only_ours) > 1.);
    assert!(area_mm2(&a.all.shared) > 3.);
}

#[test]
fn neither_travel_nor_priming_nor_wiping_bridges_a_gap() {
    let body = "G1 X10 E1\nG1 X11 E-.5\nG0 X20\nG1 E.5\nG1 X30 E1";
    let reference = "M82\nG92 E4\nG0 X30\nG1 X20 E5\nG0 X10\nG1 X0 E6";
    let d = single(body, reference);
    assert_eq!(d.all.shared.len(), 2);
    assert!(d.all.only_ours.is_empty() && d.all.only_reference.is_empty());
    let deposits = read::Read.run(&listing(body)).unwrap();
    let u = deposits[0].roles["Wall"];
    assert_eq!(
        (u.moves, u.path_nm, u.filament_nm),
        (2, 20_000_000, 2_000_000)
    );
}

#[test]
fn circular_arcs_keep_their_hole_and_use_the_correct_direction() {
    let circle = "G3 I1 J0 E1";
    let halves = "G2 X2 I1 J0 E.5\nG2 X0 I-1 J0 E.5";
    let d = single(circle, halves);
    let expected = std::f64::consts::TAU * 0.4;
    assert!((area_mm2(&d.all.shared) - expected).abs() < 0.02);
    assert!(d.all.shared.iter().any(|r| geometry::twice_area(r) < 0));
    assert!(area_mm2(&d.all.only_ours) + area_mm2(&d.all.only_reference) < 0.02);
    let opposite = single("G2 X2 I1 J0 E.5", "G3 X2 I1 J0 E.5");
    assert!(area_mm2(&opposite.all.only_ours) > 1.);
    assert!(area_mm2(&opposite.all.only_reference) > 1.);
}

#[test]
fn rejects_missing_metadata_unresolved_arcs_and_incompatible_z_schedules() {
    let valid = listing(LINE);
    for text in [
        valid.replace("; FEATURE: Wall", ""),
        valid.replace("; LINE_WIDTH: .4", ""),
        valid.replace("; LINE_WIDTH: .4", "; LINE_WIDTH: NaN"),
        valid.replace("; Z_HEIGHT: .2", "; Z_HEIGHT: .3"),
        valid.replace(LINE, "G2 X10 I1 E1"),
        valid.replace(LINE, "G1 X10 Z1 E1"),
        valid.replace(LINE, "T0\nG1 X10 E1\nT1\nG1 X20 E1"),
        valid.replace(LINE, "G1 X10"),
    ] {
        assert!(read::Read.run(&text).is_err(), "{text}");
    }
    let shifted = valid.replace(".2", ".3");
    let c = Comparison::new(valid, shifted);
    assert!(
        matches!(Engine::new(1 << 20).evaluate(&c.differences.all(), &AtomicBool::new(false)),
        Err(message) if message.contains("different layer schedules"))
    );
}

#[test]
fn lazy_masks_reuse_unchanged_layers_and_ignore_routing_and_flow() {
    let engine = Engine::new(1 << 20);
    let cancel = AtomicBool::new(false);
    let first = "G1 X10 E1\nG0 X20\nG1 X30 E1";
    let other = "G0 X30\nG1 X20 E.7 F400\nG0 X10\nG1 X0 E.6";
    // The width and role remain modal across the layer marker.
    let text = |start: &str, end: usize| {
        listing(&format!(
            "{start}\n; CHANGE_LAYER\n; Z_HEIGHT: .4\nG0 X0 Z.4\nG1 X{end} E1"
        ))
    };
    let plan = |start, end| Comparison::new(text(start, end), text(first, 9));
    let c = plan(first, 8);
    let lazy = engine
        .evaluate(&c.differences.at(LayerId(1)), &cancel)
        .unwrap();
    assert!(lazy.layer_output(&c.ours.footprints, LayerId(0)).is_none());
    assert_eq!(lazy.stats(&c.differences.node).computed, 1);
    let cold = engine.evaluate(&c.differences.all(), &cancel).unwrap();
    assert_eq!(cold.stats(&c.differences.node).computed, 1);
    let c = plan(other, 8);
    let rerouted = engine.evaluate(&c.differences.all(), &cancel).unwrap();
    assert_eq!(rerouted.stats(&c.differences.node).reused, 2);
    assert_eq!(rerouted.stats(&c.ours.footprints.node).reused, 2);
    assert_eq!(
        rerouted
            .layer_output(&c.ours.deposits, LayerId(0))
            .unwrap()
            .roles["Wall"]
            .filament_nm,
        1_300_000
    );
    let c = plan(other, 7);
    let edited = engine.evaluate(&c.differences.all(), &cancel).unwrap();
    assert_eq!(edited.stats(&c.ours.footprints.node).computed, 1);
    assert_eq!(edited.stats(&c.reference.footprints.node).computed, 0);
    assert_eq!(edited.stats(&c.differences.node).computed, 1);
    assert_eq!(cold.value[0].fingerprint(), edited.value[0].fingerprint());
    assert_ne!(cold.value[1].fingerprint(), edited.value[1].fingerprint());
}
