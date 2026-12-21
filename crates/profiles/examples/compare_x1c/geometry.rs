//! JSON view of the optional, read-only deposit comparison.
use serde_json::{Value, json};
use slicer::{
    LayerId, Slicer, area_mm2,
    replay::coverage::{Comparison, Deposits, Difference, Differences, Usage},
};
use std::{collections::BTreeMap, sync::atomic::AtomicBool};

#[derive(Default)]
struct Metrics {
    ours: Usage,
    bambu: Usage,
    shared: f64,
    only_ours: f64,
    only_bambu: f64,
}

fn usage(u: Usage) -> Value {
    json!({
        "moves": u.moves,
        "path_mm": u.path_nm as f64 / 1e6,
        "filament_mm": u.filament_nm as f64 / 1e6,
        "mean_width_mm": u.mean_width_mm(),
        "width_range_mm": (u.moves > 0).then_some([u.min_width_um as f64 / 1000., u.max_width_um as f64 / 1000.]),
    })
}

impl Metrics {
    fn include(&mut self, other: &Self) {
        self.ours.include(other.ours);
        self.bambu.include(other.bambu);
        self.shared += other.shared;
        self.only_ours += other.only_ours;
        self.only_bambu += other.only_bambu;
    }

    fn measure(&mut self, delta: &Difference) {
        self.shared = area_mm2(&delta.shared);
        self.only_ours = area_mm2(&delta.only_ours);
        self.only_bambu = area_mm2(&delta.only_reference);
    }

    fn value(&self, detail: Option<&Difference>) -> Value {
        let union = self.shared + self.only_ours + self.only_bambu;
        let mut v = json!({
            "ours": usage(self.ours),
            "bambu": usage(self.bambu),
            "filament_delta_mm": (self.ours.filament_nm as f64 - self.bambu.filament_nm as f64) / 1e6,
            "shared_mm2": self.shared,
            "only_ours_mm2": self.only_ours,
            "only_bambu_mm2": self.only_bambu,
            "symmetric_difference_mm2": self.only_ours + self.only_bambu,
            "iou": (union > 0.).then(|| self.shared / union),
        });
        if let Some(d) = detail {
            v["polygons_um"] = json!({
                "shared": d.shared,
                "only_ours": d.only_ours,
                "only_bambu": d.only_reference,
            });
        }
        v
    }
}

#[derive(Default)]
struct Summary {
    all: Metrics,
    roles: BTreeMap<String, Metrics>,
    different_roles: f64,
}

impl Summary {
    fn layer(d: &Differences, ours: &Deposits, bambu: &Deposits) -> Self {
        let mut layer = Summary::default();
        layer.all.measure(&d.all);
        layer.different_roles = area_mm2(&d.different_roles);
        for (role, delta) in &d.roles {
            let m = layer.roles.entry(role.clone()).or_default();
            m.ours = ours.roles.get(role).copied().unwrap_or_default();
            m.bambu = bambu.roles.get(role).copied().unwrap_or_default();
            m.measure(delta);
            layer.all.ours.include(m.ours);
            layer.all.bambu.include(m.bambu);
        }
        layer
    }

    fn include(&mut self, layer: &Self) {
        self.all.include(&layer.all);
        self.different_roles += layer.different_roles;
        for (name, m) in &layer.roles {
            self.roles.entry(name.clone()).or_default().include(m);
        }
    }

    fn value(&self, detail: Option<&Differences>) -> Value {
        let roles: BTreeMap<_, _> = self
            .roles
            .iter()
            .map(|(name, m)| (name, m.value(detail.map(|d| &d.roles[name]))))
            .collect();
        let mut all = self.all.value(detail.map(|d| &d.all));
        all["shared_different_roles_mm2"] = json!(self.different_roles);
        if let Some(d) = detail {
            all["polygons_um"]["shared_different_roles"] = json!(d.different_roles);
        }
        json!({"all":all, "roles":roles})
    }
}

/// Keep net totals and absolute residuals separate. A missing strand at
/// one height cannot cancel an extra strand at another height, nor can
/// excess infill cancel a missing wall when grouping by feature.
#[derive(Default)]
struct AbsoluteErrors {
    path_nm: u128,
    filament_nm: u128,
    feature_path_nm: u128,
    feature_filament_nm: u128,
    travel_mm: f64,
    retractions: u64,
}

impl AbsoluteErrors {
    fn include(
        &mut self,
        layer: &Summary,
        index: usize,
        ours: &Value,
        studio: &Value,
    ) -> Result<(), String> {
        let n = index.to_string();
        let incoming = |motion: &Value| -> Result<(f64, u64), String> {
            // A layer with no moving deposits has no incoming transfer.
            let Some(v) = motion["gaps"]["by_destination_layer"].get(&n) else {
                return Ok((0., 0));
            };
            Ok((
                v["travel_mm"].as_f64().ok_or("Missing incoming travel")?,
                v["retractions"]
                    .as_u64()
                    .ok_or("Missing incoming retractions")?,
            ))
        };
        let (a, x) = incoming(ours)?;
        let (b, y) = incoming(studio)?;
        self.travel_mm += (a - b).abs();
        self.retractions += x.abs_diff(y);
        let all = &layer.all;
        self.path_nm += u128::from(all.ours.path_nm.abs_diff(all.bambu.path_nm));
        self.filament_nm += u128::from(all.ours.filament_nm.abs_diff(all.bambu.filament_nm));
        for m in layer.roles.values() {
            self.feature_path_nm += u128::from(m.ours.path_nm.abs_diff(m.bambu.path_nm));
            self.feature_filament_nm +=
                u128::from(m.ours.filament_nm.abs_diff(m.bambu.filament_nm));
        }
        Ok(())
    }

    fn value(self) -> Value {
        json!({
            "by_layer": {
                "path_mm": self.path_nm as f64 / 1e6,
                "filament_mm": self.filament_nm as f64 / 1e6,
                "incoming_travel_mm": self.travel_mm,
                "incoming_retractions": self.retractions,
            },
            "by_layer_and_feature": {
                "path_mm": self.feature_path_nm as f64 / 1e6,
                "filament_mm": self.feature_filament_nm as f64 / 1e6,
            }
        })
    }
}

// Cross-check the independent motion report so a parser or feature boundary
// change cannot silently drop a portion of one listing.
fn check(usage: Usage, motion: &Value) -> Result<(), String> {
    if usage.moves == 0 && motion.is_null() {
        return Ok(());
    }
    let tolerance = 0.0000005 * usage.moves as f64 + 1e-6;
    let matches = |key: &str, nm: u64| {
        motion[key]
            .as_f64()
            .is_some_and(|mm| (mm - nm as f64 / 1e6).abs() <= tolerance)
    };
    if motion["segments"] != usage.moves
        || !matches("filament_mm", usage.filament_nm)
        || !matches("path_mm", usage.path_nm)
    {
        return Err("Footprint replay disagrees with model deposition".into());
    }
    Ok(())
}

pub(super) fn compare(
    slicer: &Slicer,
    ours: String,
    studio: String,
    draw: &[usize],
    candidate_motion: &Value,
    studio_motion: &Value,
) -> Result<Value, String> {
    let plan = Comparison::new(ours, studio);
    let run = slicer
        .engine
        .evaluate(&plan.differences.all(), &AtomicBool::new(false))?;
    if let Some(n) = draw.iter().find(|&&n| n == 0 || n > run.value.len()) {
        return Err(format!("Layer {n} is outside 1..={}", run.value.len()));
    }
    let mut totals = Summary::default();
    let mut errors = AbsoluteErrors::default();
    let mut layers = Vec::with_capacity(run.value.len());
    for (i, delta) in run.value.iter().enumerate() {
        let id = LayerId(i);
        let ours = run
            .layer_output(&plan.ours.deposits, id)
            .ok_or("Missing candidate deposits")?;
        let studio = run
            .layer_output(&plan.reference.deposits, id)
            .ok_or("Missing reference deposits")?;
        let layer = Summary::layer(delta, ours, studio);
        errors.include(&layer, i + 1, candidate_motion, studio_motion)?;
        totals.include(&layer);
        let mut value = layer.value(draw.contains(&(i + 1)).then_some(delta));
        value["layer"] = json!(i + 1);
        value["z_mm"] = json!(run.value.schedule().span_um(id).unwrap().end as f64 / 1000.);
        layers.push(value);
    }
    check(totals.all.ours, &candidate_motion["deposition"])?;
    check(totals.all.bambu, &studio_motion["deposition"])?;
    for (role, m) in &totals.roles {
        check(m.ours, &candidate_motion["features"][role])
            .map_err(|e| format!("Candidate {role} · {e}"))?;
        check(m.bambu, &studio_motion["features"][role])
            .map_err(|e| format!("Studio {role} · {e}"))?;
    }
    Ok(json!({
        "basis":"Nominal XY footprints in plate coordinates, by emitted FEATURE and LINE_WIDTH",
        "totals":totals.value(None),
        "sum_absolute_errors":errors.value(),
        "layers":layers,
    }))
}

#[test]
fn report_weights_width_by_path_and_area_by_union_and_limits_polygon_details() {
    let candidate = "M83
G1 X0 Y0 Z.2
; CHANGE_LAYER
; Z_HEIGHT: .2
; FEATURE: Wall
; LINE_WIDTH: .4
G1 X1 E.1 F3000
; CHANGE_LAYER
; Z_HEIGHT: .4
G1 Z.4
; LINE_WIDTH: .6
G1 X4 E.6";
    let studio = candidate
        .replace("Wall", "Skin")
        .replace("X4 E.6", "X4 E.3");
    let ours = super::model(candidate, None, &[]).unwrap();
    let reference = super::model(&studio, None, &[]).unwrap();
    let run = |draw: &[usize]| {
        compare(
            &Slicer::default(),
            candidate.to_owned(),
            studio.clone(),
            draw,
            &ours,
            &reference,
        )
    };
    let g = run(&[2]).unwrap();
    let total = &g["totals"]["all"];
    let errors = &g["sum_absolute_errors"];
    assert_eq!(errors["by_layer"]["path_mm"], 0.);
    assert_eq!(errors["by_layer"]["filament_mm"], 0.3);
    assert_eq!(errors["by_layer_and_feature"]["path_mm"], 8.);
    assert_eq!(errors["by_layer_and_feature"]["filament_mm"], 1.1);
    assert_eq!(errors["by_layer"]["incoming_travel_mm"], 0.);
    assert_eq!(errors["by_layer"]["incoming_retractions"], 0);
    assert_eq!(total["iou"], 1.);
    assert_eq!(total["filament_delta_mm"], 0.3);
    assert_eq!(total["shared_different_roles_mm2"], total["shared_mm2"]);
    assert_eq!(total["ours"]["mean_width_mm"], 0.55);
    assert_eq!(total["ours"]["width_range_mm"], json!([0.4, 0.6]));
    assert_eq!(g["totals"]["roles"]["Wall"]["iou"], 0.);
    assert_eq!(
        g["totals"]["roles"]["Skin"]["ours"]["mean_width_mm"],
        Value::Null
    );
    let layers = g["layers"].as_array().unwrap();
    assert!(layers[0]["all"].get("polygons_um").is_none());
    assert_eq!(layers[1]["z_mm"], 0.4);
    // At 1 mm with a 0.6 mm bead, the round cap reaches 700 µm to
    // within the polygon kernel's 1 µm arc tolerance.
    let left = layers[1]["all"]["polygons_um"]["shared"][0][0][0]
        .as_i64()
        .unwrap();
    assert!(left.abs_diff(700) <= 1);
    assert!(layers[1]["roles"]["Wall"]["polygons_um"]["only_ours"].is_array());
    assert!(run(&[0]).is_err());
    assert!(run(&[3]).is_err());
}

#[test]
fn absolute_errors_preserve_opposite_differences_on_separate_layers() {
    let motion = json!({"gaps":{"by_destination_layer":{
        "1":{"travel_mm":10.25,"retractions":1},
        "2":{"travel_mm":1.25,"retractions":0}
    }}});
    let other = json!({"gaps":{"by_destination_layer":{
        "1":{"travel_mm":1.25,"retractions":0},
        "2":{"travel_mm":10.25,"retractions":1}
    }}});
    let mut layer = Summary::default();
    layer.all.ours.path_nm = 2_500_000;
    layer.all.bambu.path_nm = 1_000_000;
    let mut errors = AbsoluteErrors::default();
    errors.include(&layer, 1, &motion, &other).unwrap();
    std::mem::swap(&mut layer.all.ours, &mut layer.all.bambu);
    errors.include(&layer, 2, &motion, &other).unwrap();
    let result = errors.value();
    assert_eq!(result["by_layer"]["path_mm"], 3.);
    assert_eq!(result["by_layer"]["incoming_travel_mm"], 18.);
    assert_eq!(result["by_layer"]["incoming_retractions"], 2);
}
