# Code ported from other projects

The workspace is licensed under the [GNU AGPL, version 3](../LICENSE). Parts
of it are Rust ports of code under other licences. Those need their notices
and texts kept with the source. The head of each file names what it ports.

| Ported from | Copyright | Licence | In |
|---|---|---|---|
| Bambu Studio 02.09.02.62, PrusaSlicer, Slic3r | Bambu Lab, Prusa Research, Alessandro Ranellucci and contributors | AGPL-3.0 | `crates/clipper6`, `crates/mesh/src/studio`, `crates/slicer`, `crates/studio` |
| Arachne | Ultimaker B.V. and contributors | AGPL-3.0, as part of Bambu Studio | `crates/studio/src/arachne`, `crates/slicer/src/solid/bands.rs` |
| libnest2d | its contributors | LGPL-3.0 | `crates/studio/src/arrange.rs`, `crates/studio/src/arrange/{calipers,nfp}.rs` |
| NLopt 2.5.0, `LN_SBPLX` | 2007-2014 Massachusetts Institute of Technology | [MIT](MIT-NLopt.txt) | `crates/studio/src/arrange/subplex.rs` |
| ArcWelderLib | Brad Hochgesang | AGPL-3.0, as part of Bambu Studio | `crates/studio/src/{arcs,track}.rs`, `crates/slicer/src/classic/arcs.rs` |
| libigl, AABB tree | 2015 Alec Jacobson | [MPL-2.0](MPL-2.0.txt) | `crates/studio/src/aabb_lines.rs`, `crates/studio/src/seam/visibility/ray.rs`, `crates/slicer/src/seam/visibility/ray.rs`, `crates/slicer/src/bridge/expansion/index.rs` |
| ADMesh | 1995, 1996 Anthony D. Martin; 2013, 2014 its contributors | GPL-2.0-or-later | `crates/mesh/src/studio/admesh.rs` |
| Clipper 6.2.9 | Angus Johnson 2010-2015 | [BSL-1.0](BSL-1.0.txt) | `crates/clipper6/src/{clipper,offset,polytree}.rs` |
| Clipper 2.1.5.2 | Angus Johnson 2010-2024 | [BSL-1.0](BSL-1.0.txt) | `crates/studio/src/clip2` |
| Boost.Polygon 1.84 | Andrii Sydorchuk 2010-2012 | [BSL-1.0](BSL-1.0.txt) | `crates/studio/src/voronoi` |
| LLVM libc++ | the LLVM Project contributors | [Apache-2.0](Apache-2.0.txt) with the [LLVM exception](LLVM-exception.txt) | `crates/clipper6/src/sort.rs`, `crates/mesh/src/studio/sort.rs`, `crates/studio/src/{bridge_direction,random}.rs`, `crates/studio/src/voronoi/tree.rs` |
| Eigen 3.3.7, `FullPivHouseholderQR` | 2008-2009 Gael Guennebaud, 2009 Benoit Jacob | [MPL-2.0](MPL-2.0.txt) | `crates/studio/src/seam/spline.rs` |

The ports are changed versions: they are written in Rust, leave out what the
slicer does not reach and use other data structures.
