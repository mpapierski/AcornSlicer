//! Contact geometry for a sliced plate. Keep placement separate from local
//! cross-sections, and independent of tool paths, scripts and transport.
use crate::{Plan, Point, Regions, Report};
use mesh::ObjectId;
use pipeline::{Artifact, Port, Result, Stage};

#[derive(Debug, Hash, PartialEq, Eq)]
pub struct Contact {
    pub id: ObjectId,
    /// Machine-space bounds in micrometres, before elephant foot correction.
    pub min: Point,
    pub max: Point,
    /// Twice the signed material area in square micrometres. Holes subtract.
    pub twice_area: i128,
}

#[derive(Default, Debug, Hash, PartialEq, Eq)]
pub struct PlateLayout {
    pub contacts: Vec<Contact>,
    pub missing: Vec<ObjectId>,
}

#[derive(Hash)]
struct Layout {
    origin: Point,
}

type Placements = Vec<(ObjectId, Point)>;
type Sections = Vec<Artifact<Option<Artifact<Regions>>>>;

impl Stage for Layout {
    type Input = (Artifact<Placements>, Artifact<Sections>);
    type Output = PlateLayout;
    const NAME: &'static str = "Plate layout";

    fn settings(&self) -> String {
        "First layer · projected material area and machine coordinates".into()
    }
    fn run(&self, (placements, sections): &Self::Input) -> Result<Self::Output> {
        if placements.len() != sections.len() {
            return Err("Object and contact counts differ".into());
        }
        let mut layout = PlateLayout::default();
        for (&(id, shift), section) in placements.iter().zip(sections.iter()) {
            let mut min = [i64::MAX; 2];
            let mut max = [i64::MIN; 2];
            let mut twice_area = 0i128;
            if let Some(regions) = &**section {
                for ring in regions.iter() {
                    for (&[x, y], &[u, v]) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                        twice_area += i128::from(x) * i128::from(v) - i128::from(y) * i128::from(u);
                        for (axis, local) in [x, y].into_iter().enumerate() {
                            let p = local
                                .checked_add(shift[axis])
                                .and_then(|v| v.checked_add(self.origin[axis]))
                                .ok_or("Plate coordinate overflow")?;
                            min[axis] = min[axis].min(p);
                            max[axis] = max[axis].max(p);
                        }
                    }
                }
            }
            if twice_area > 0 {
                layout.contacts.push(Contact {
                    id,
                    min,
                    max,
                    twice_area,
                });
            } else {
                layout.missing.push(id);
            }
        }
        Ok(layout)
    }

    fn bytes(out: &PlateLayout) -> usize {
        out.contacts.capacity() * size_of::<Contact>() + out.missing.capacity() * size_of::<ObjectId>()
    }
}

pub(crate) fn attach(plan: &Plan) -> Port<PlateLayout> {
    let placements = plan.plate.derive("XY placement", |plate| {
        plate
            .objects
            .iter()
            .map(|o| (o.id, o.offset().map(|x| (f64::from(x) * 1000.).round() as i64)))
            .collect::<Placements>()
    });
    let contacts = Port::gather(
        plan.branches
            .iter()
            .map(|b| {
                b.regions
                    .all()
                    .derive("Contact layer", |stack| stack.first().cloned())
            })
            .collect(),
    );
    placements.zip(&contacts).then(Layout {
        origin: plan.planning.job.firmware.origin_um,
    })
}

impl Report {
    pub fn plate_layout(&self) -> Option<&PlateLayout> {
        Some(
            self.run
                .output(self.plan.composition.as_ref()?.layout.as_ref()?)?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn holes_islands_missing_sections_and_offsets() {
        let a = ObjectId(20);
        let b = ObjectId(30);
        let regions = vec![
            vec![[0, 0], [10, 0], [10, 10], [0, 10]],
            vec![[2, 2], [2, 8], [8, 8], [8, 2]],
            vec![[14, 0], [16, 0], [16, 3], [14, 3]],
        ];
        let sections = Artifact::new(vec![
            Artifact::new(Some(Artifact::new(regions))),
            Artifact::new(None),
        ]);
        let places = Artifact::new(vec![(a, [400, 600]), (b, [600, 600])]);
        let layout = Layout { origin: [-200, -800] }.run(&(places, sections)).unwrap();
        assert_eq!(
            layout.contacts,
            [Contact {
                id: a,
                min: [200, -200],
                max: [216, -190],
                twice_area: 2 * (100 - 36 + 6)
            }]
        );
        assert_eq!(layout.missing, [b]);
    }
}
