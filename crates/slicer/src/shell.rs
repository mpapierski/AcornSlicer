//! Protect the fill below a rising wall and above a receding one. A
//! column can remain sparse only where the neighbouring wall offsets
//! also leave room for fill. This step consumes geometry before routing
//! or bridge generation, so there is no feedback from planned paths.
use crate::{FillAreas, Regions, Strength, geometry, stages::Normalize};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};

pub struct ShellBranch {
    pub mask: LayerPort<Regions>,
    pub areas: LayerPort<FillAreas>,
}

impl ShellBranch {
    pub(crate) fn build(
        interior: &LayerPort<Regions>,
        fill: &LayerPort<FillAreas>,
        strength: Strength,
        first_pitch_um: i64,
        pitch_um: i64,
    ) -> Self {
        let depth = |layers: u8| {
            if strength.walls == 0 {
                0
            } else {
                i32::from(layers.saturating_sub(1))
            }
        };
        let below = depth(strength.bottom_layers);
        let above = depth(strength.top_layers);
        let adjacent = interior
            .window(-below..=above, Boundary::Empty)
            .expect("current layer included");
        let sparse = fill.select("Sparse candidate", |f| &f.sparse);
        let project = |pitch_um| Project {
            below,
            above,
            pitch_um,
        };
        let mask = adjacent
            .zip(&sparse)
            .map_first(project(first_pitch_um), project(pitch_um));
        let areas = fill.zip(&mask).map(Reinforce);
        Self { mask, areas }
    }
}

#[derive(Hash)]
struct Project {
    below: i32,
    above: i32,
    pitch_um: i64,
}
impl Stage for Project {
    type Input = (Artifact<Window<Regions>>, Artifact<Regions>);
    type Output = Regions;
    const NAME: &'static str = "Vertical shell";
    fn settings(&self) -> String {
        format!(
            "Wall insets · {} above · {} below · {:.3} mm pitch",
            self.above,
            self.below,
            self.pitch_um as f64 / 1000.
        )
    }
    fn run(&self, (stack, sparse): &Self::Input) -> Result<Regions> {
        let here = stack.at(0).expect("current layer");
        if sparse.is_empty() || here.is_empty() || (self.above == 0 && self.below == 0) {
            return Ok(vec![]);
        }
        if self.pitch_um <= 0 {
            return Err("Expected positive solid line pitch".into());
        }
        let mut common: Option<Regions> = None;
        let mut last = here.fingerprint();
        for other in stack.present() {
            if other.fingerprint() == here.fingerprint() || other.fingerprint() == last {
                continue;
            }
            last = other.fingerprint();
            let shared = geometry::intersection(common.as_deref().unwrap_or(here), other)?;
            if shared.is_empty() {
                return Ok((**sparse).clone());
            }
            common = Some(shared);
        }
        let Some(common) = common else {
            return Ok(vec![]);
        };
        // Use the unexpanded current boundary so a constant vertical wall
        // does not acquire a strip of solid fill from the overlap setting.
        let band = geometry::difference(here, &common)?;
        let extra = geometry::intersection(sparse, &band)?;
        if extra.is_empty() {
            return Ok(vec![]);
        }
        // Open sub-line slivers, close holes too narrow for sparse lines,
        // and leave a small margin for the outermost solid line.
        let open = self.pitch_um * 325 / 1000;
        let close = self.pitch_um * 6 / 10;
        let seed = geometry::Insets::new(&extra).at(open)?;
        if seed.is_empty() {
            return Ok(vec![]);
        }
        let grown = geometry::expand(&seed, open + close)?;
        let solid = geometry::Insets::new(&grown).at(close - self.pitch_um / 5)?;
        geometry::intersection(sparse, &solid)
    }
    fn bytes(out: &Regions) -> usize {
        Normalize::bytes(out)
    }
}

#[derive(Hash)]
struct Reinforce;
impl Stage for Reinforce {
    type Input = (Artifact<FillAreas>, Artifact<Regions>);
    type Output = FillAreas;
    const NAME: &'static str = "Reinforce fill";
    fn settings(&self) -> String {
        "Move wall projections from sparse to solid before bridge detection".into()
    }
    fn run(&self, (fill, mask): &Self::Input) -> Result<FillAreas> {
        if mask.is_empty() {
            return Ok(FillAreas {
                top: fill.top.clone(),
                bottom: fill.bottom.clone(),
                sparse: fill.sparse.clone(),
            });
        }
        let mut solid = (*fill.top).clone();
        solid.extend(mask.iter().cloned());
        Ok(FillAreas {
            top: Artifact::new(geometry::normalize(&solid)?),
            bottom: fill.bottom.clone(),
            sparse: Artifact::new(geometry::difference(&fill.sparse, mask)?),
        })
    }
    fn bytes(out: &FillAreas) -> usize {
        size_of::<FillAreas>() + Normalize::bytes(&out.top) + Normalize::bytes(&out.sparse)
    }
}
