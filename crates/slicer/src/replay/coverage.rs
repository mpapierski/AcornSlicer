//! Offline comparison of two tagged, single-tool model listings in plate coordinates.
//! No reference input is a dependency of slicing, routing or publication.
use crate::{Regions, Ring, geometry, stages::Normalize};
use pipeline::{Artifact, LayerPort, Port, Result, Stage};
use std::collections::{BTreeMap, BTreeSet};

mod read;
pub use read::{Deposits, Usage};
#[cfg(test)]
mod tests;

pub struct Listing {
    pub deposits: LayerPort<Deposits>,
    pub footprints: LayerPort<Footprints>,
}

impl Listing {
    fn new(label: &'static str, text: String) -> Self {
        let deposits = Port::source(label, Artifact::new(text))
            .then(read::Read)
            .layers();
        let footprints = deposits
            .select("Tagged XY strokes", |d| &d.strokes)
            .map(Sweep);
        Self {
            deposits,
            footprints,
        }
    }
}

pub struct Comparison {
    pub ours: Listing,
    pub reference: Listing,
    pub differences: LayerPort<Differences>,
}

impl Comparison {
    /// Evaluate `differences.at(id)` for a single physical layer, or
    /// `differences.all()` for a report. Pairing requires identical Z schedules.
    pub fn new(ours: String, reference: String) -> Self {
        let ours = Listing::new("Candidate listing", ours);
        let reference = Listing::new("Reference listing", reference);
        let differences = ours.footprints.zip(&reference.footprints).map(Compare);
        Self {
            ours,
            reference,
            differences,
        }
    }
}

#[derive(Hash, PartialEq, Eq, PartialOrd, Ord)]
struct Stroke {
    width_um: i64,
    points: Ring,
}
type Strokes = BTreeMap<String, Vec<Stroke>>;

#[derive(Hash)]
pub struct Footprints {
    pub all: Regions,
    pub roles: BTreeMap<String, Regions>,
}

#[derive(Hash)]
struct Sweep;
impl Stage for Sweep {
    type Input = Strokes;
    type Output = Footprints;
    const NAME: &'static str = "Nominal bead footprints";
    fn settings(&self) -> String {
        "Tagged widths · round caps and joins · positive winding".into()
    }
    fn run(&self, strokes: &Strokes) -> Result<Footprints> {
        let mut roles = BTreeMap::new();
        let mut all = vec![];
        for (role, paths) in strokes {
            let from = all.len();
            for stroke in paths {
                all.extend(geometry::stroke_area(&stroke.points, stroke.width_um)?);
            }
            roles.insert(role.clone(), geometry::normalize(&all[from..])?);
        }
        // Union the original sweeps independently of the role partition.
        // Overlaps between e.g. walls and infill count only once.
        all.sort_unstable();
        Ok(Footprints {
            all: geometry::normalize(&all)?,
            roles,
        })
    }
    fn bytes(out: &Footprints) -> usize {
        Normalize::bytes(&out.all) + out.roles.values().map(Normalize::bytes).sum::<usize>()
    }
}

#[derive(Hash)]
pub struct Differences {
    pub all: Difference,
    pub roles: BTreeMap<String, Difference>,
    /// Subset of `all.shared` where no feature is present in both listings.
    /// A wall overlapping fill on both sides still has a matching feature.
    pub different_roles: Regions,
}

/// Disjoint portions of the two nominal footprints. Clockwise rings are holes.
#[derive(Hash)]
pub struct Difference {
    pub shared: Regions,
    pub only_ours: Regions,
    pub only_reference: Regions,
}

impl Difference {
    fn between(ours: &[Ring], reference: &[Ring]) -> Result<Self> {
        if ours == reference {
            return Ok(Self {
                shared: ours.to_vec(),
                only_ours: vec![],
                only_reference: vec![],
            });
        }
        Ok(Self {
            shared: geometry::intersection(ours, reference)?,
            only_ours: geometry::difference(ours, reference)?,
            only_reference: geometry::difference(reference, ours)?,
        })
    }

    fn bytes(&self) -> usize {
        Normalize::bytes(&self.shared)
            + Normalize::bytes(&self.only_ours)
            + Normalize::bytes(&self.only_reference)
    }
}

#[derive(Hash)]
struct Compare;
impl Stage for Compare {
    type Input = (Artifact<Footprints>, Artifact<Footprints>);
    type Output = Differences;
    const NAME: &'static str = "Compare bead footprints";
    fn settings(&self) -> String {
        "Shared and one-sided coverage · combined and by feature".into()
    }
    fn run(&self, (ours, reference): &Self::Input) -> Result<Differences> {
        let names = ours
            .roles
            .keys()
            .chain(reference.roles.keys())
            .collect::<BTreeSet<_>>();
        let mut roles = BTreeMap::new();
        for name in names {
            let a = ours.roles.get(name).map_or(&[][..], Vec::as_slice);
            let b = reference.roles.get(name).map_or(&[][..], Vec::as_slice);
            roles.insert(name.clone(), Difference::between(a, b)?);
        }
        let all = Difference::between(&ours.all, &reference.all)?;
        let different_roles = if ours.roles == reference.roles || all.shared.is_empty() {
            vec![]
        } else {
            let matched = roles
                .values()
                .flat_map(|d| d.shared.iter().cloned())
                .collect::<Regions>();
            geometry::difference(&all.shared, &geometry::normalize(&matched)?)?
        };
        Ok(Differences {
            all,
            roles,
            different_roles,
        })
    }
    fn bytes(out: &Differences) -> usize {
        out.all.bytes()
            + Normalize::bytes(&out.different_roles)
            + out.roles.values().map(Difference::bytes).sum::<usize>()
    }
}
