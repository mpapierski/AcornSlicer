//! A point needs solid fill if the column of material above or below it
//! ends within the requested depth. Classify material before applying the
//! current layer's wall inset so a wall edit never changes neighbouring masks.
pub(crate) mod monotonic;
mod surfaces;
pub(crate) mod traversal;
use crate::{
    Direction, InfillPaths, Regions,
    geometry::{self, Pattern},
    stages::{Normalize, Rectilinear},
};
use pipeline::{Artifact, Boundary, LayerPort, Result, Stage, Window};
pub use surfaces::{SurfaceSettings, TopPattern};
pub(crate) use surfaces::{Faces, Prepare, opened_face};

#[derive(Clone, Copy, Hash)]
pub(crate) enum Side {
    Top,
    Bottom,
}

impl Side {
    pub fn mask(self, regions: &LayerPort<Regions>, layers: u8) -> LayerPort<Regions> {
        let n = i32::from(layers);
        let offsets = match self {
            Self::Top => 0..=n,
            Self::Bottom => -n..=0,
        };
        regions
            .window(offsets, Boundary::Empty)
            .expect("skin windows always include the current layer")
            .map(Exposure { side: self, layers })
    }
}

#[derive(Hash)]
struct Exposure {
    side: Side,
    layers: u8,
}

impl Stage for Exposure {
    type Input = Window<Regions>;
    type Output = Regions;
    const NAME: &'static str = "Skin mask";

    fn settings(&self) -> String {
        let side = match self.side {
            Side::Top => "Top",
            Side::Bottom => "Bottom",
        };
        format!("{side} · {} layers", self.layers)
    }

    fn run(&self, window: &Window<Regions>) -> Result<Regions> {
        let here = window.at(0).expect("current layer is real");
        if self.layers == 0 || here.is_empty() {
            return Ok(vec![]);
        }
        // Outside the object is air. A gap within the stack has the same
        // effect, even if the material reappears in a more distant layer.
        if window.present().len() <= usize::from(self.layers) {
            return Ok((**here).clone());
        }
        let mut covered: Option<Regions> = None;
        let mut last = here.fingerprint();
        for neighbour in window.present() {
            let hash = neighbour.fingerprint();
            if hash == here.fingerprint() || hash == last {
                continue;
            }
            last = hash;
            let common = match covered {
                None => (**neighbour).clone(),
                Some(ref previous) => geometry::intersection(previous, neighbour)?,
            };
            if common.is_empty() {
                return Ok((**here).clone());
            }
            covered = Some(common);
        }
        match covered {
            Some(common) => geometry::difference(here, &common),
            None => Ok(vec![]),
        }
    }

    fn bytes(r: &Regions) -> usize {
        Normalize::bytes(r)
    }
}

/// A partition of the post-wall interior. Each projection has its own digest.
#[derive(Hash)]
pub struct FillAreas {
    /// Present once exterior faces have been separated from buried material.
    pub internal: Option<Artifact<Regions>>,
    pub top: Artifact<Regions>,
    pub bottom: Artifact<Regions>,
    pub sparse: Artifact<Regions>,
}

#[derive(Hash)]
pub(crate) struct SplitFill;

type Masks = (Artifact<Regions>, Artifact<Regions>);
impl Stage for SplitFill {
    type Input = (Artifact<Regions>, Artifact<Masks>);
    type Output = FillAreas;
    const NAME: &'static str = "Split fill";
    const VERSION: u32 = 2;

    fn settings(&self) -> String {
        "Top, bottom, then sparse".into()
    }

    fn run(&self, (interior, masks): &Self::Input) -> Result<FillAreas> {
        // Thin parts can be exposed on both sides. Assign the overlap once.
        let (top, remainder) = split(interior, &masks.0)?;
        let (bottom, sparse) = split(&remainder, &masks.1)?;
        Ok(FillAreas {
            top,
            bottom,
            sparse,
            internal: None,
        })
    }

    fn bytes(p: &FillAreas) -> usize {
        size_of::<FillAreas>()
            + Normalize::bytes(&p.top)
            + Normalize::bytes(&p.bottom)
            + Normalize::bytes(&p.sparse)
            + p.internal.as_deref().map_or(0, Normalize::bytes)
    }
}

fn split(area: &Artifact<Regions>, mask: &Regions) -> Result<Masks> {
    if area.is_empty() || mask.is_empty() {
        return Ok((Artifact::new(vec![]), area.clone()));
    }
    let inside = geometry::intersection(area, mask)?;
    if inside.is_empty() {
        return Ok((Artifact::new(inside), area.clone()));
    }
    let rest = geometry::difference(area, mask)?;
    if rest.is_empty() {
        return Ok((area.clone(), Artifact::new(rest)));
    }
    Ok((Artifact::new(inside), Artifact::new(rest)))
}

/// Top and bottom use the same generator. The output port carries the
/// printing role, so identical line geometry can share a cache entry.
#[derive(Hash)]
pub(crate) struct SolidLines {
    pub line: crate::bead::Line,
}

impl Stage for SolidLines {
    type Input = (Artifact<Regions>, Artifact<Direction>);
    type Output = InfillPaths;
    const NAME: &'static str = "Solid lines";

    fn settings(&self) -> String {
        format!("Solid · 0° / 90° · {}", self.line)
    }

    fn run(&self, (area, direction): &Self::Input) -> Result<InfillPaths> {
        Ok(InfillPaths {
            runs: Vec::new(),
            width_um: self.line.width_um,
            segments: geometry::lines(
                area,
                **direction == Direction::Vertical,
                self.line,
                Pattern::Solid,
            )?,
        })
    }

    fn bytes(paths: &InfillPaths) -> usize {
        Rectilinear::bytes(paths)
    }
}
