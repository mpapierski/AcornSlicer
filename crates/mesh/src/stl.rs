//! Binary and ASCII STL reader.

use crate::studio::{Facet, StlFile};
use crate::{IndexedMesh, Mesh};
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum StlError {
    /// A binary file that does not end with a whole facet.
    Truncated { expected: usize, actual: usize },
    /// ASCII STL with a malformed line.
    Syntax { line: usize, message: String },
    /// The file parsed but contains no triangles.
    Empty,
    /// A vertex coordinate is infinite (1-based triangle number).
    NonFinite { triangle: usize },
}

impl fmt::Display for StlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StlError::Truncated { expected, actual } => {
                write!(f, "binary STL truncated: expected {expected} bytes, got {actual}")
            }
            StlError::Syntax { line, message } => write!(f, "ASCII STL line {line}: {message}"),
            StlError::Empty => write!(f, "STL contains no triangles"),
            StlError::NonFinite { triangle } => {
                write!(f, "triangle {triangle} has an infinite coordinate")
            }
        }
    }
}

impl std::error::Error for StlError {}

const HEADER_LEN: usize = 80;

/// Reads and repairs an STL file like Bambu Studio's import does, see
/// `studio::StlFile`. Text or binary follows from the size and the content,
/// never from a leading `solid`. Facets with a NaN coordinate are dropped.
pub fn parse_stl(bytes: &[u8]) -> Result<Mesh, StlError> {
    let stl = StlFile::open(bytes)?;
    // Studio lets infinities through. We do not slice them.
    let finite = |f: &Facet| f.vertex.iter().flatten().all(|v| v.is_finite());
    if let Some(i) = stl.facets.iter().position(|f| !finite(f)) {
        return Err(StlError::NonFinite { triangle: i + 1 });
    }
    let mesh = Mesh::from_import(IndexedMesh::from_stl(stl));
    if mesh.is_empty() {
        return Err(StlError::Empty);
    }
    Ok(mesh)
}

/// Encodes a mesh as binary STL (used by tests and handy for exporting).
pub fn write_binary_stl(mesh: &Mesh) -> Vec<u8> {
    let mut out = vec![0u8; HEADER_LEN];
    out.extend_from_slice(&(mesh.triangle_count() as u32).to_le_bytes());
    for (i, n) in mesh.normals.iter().enumerate() {
        for c in n.iter().chain(mesh.positions[i * 3..i * 3 + 3].iter().flatten()) {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASCII_TETRA: &str = "solid tetra
  facet normal 0 0 -1
    outer loop
      vertex 0 0 0
      vertex 0 1 0
      vertex 1 0 0
    endloop
  endfacet
  facet normal 0 -1 0
    outer loop
      vertex 0 0 0
      vertex 1 0 0
      vertex 0 0 1
    endloop
  endfacet
  facet normal -1 0 0
    outer loop
      vertex 0 0 0
      vertex 0 0 1
      vertex 0 1 0
    endloop
  endfacet
  facet normal 1 1 1
    outer loop
      vertex 1 0 0
      vertex 0 1 0
      vertex 0 0 1
    endloop
  endfacet
endsolid tetra
";

    #[test]
    fn parses_ascii() {
        let m = parse_stl(ASCII_TETRA.as_bytes()).unwrap();
        assert_eq!(m.triangle_count(), 4);
        let b = m.bounds().unwrap();
        assert_eq!(b.min, [0.0; 3]);
        assert_eq!(b.max, [1.0; 3]);
        // First facet is wound clockwise from above -> normal points down.
        assert_eq!(m.normals[0], [0.0, 0.0, -1.0]);
    }

    #[test]
    fn parses_ascii_scientific_and_crlf() {
        let src = ASCII_TETRA.replace('\n', "\r\n").replace("vertex 1 0 0", "vertex 1.0e0 0E0 -0.0");
        let m = parse_stl(src.as_bytes()).unwrap();
        assert_eq!(m.triangle_count(), 4);
    }

    #[test]
    fn binary_roundtrip() {
        let cube = Mesh::cuboid([-1.0, -2.0, -3.0], [1.0, 2.0, 3.0]);
        let bytes = write_binary_stl(&cube);
        assert_eq!(bytes.len(), 84 + 12 * 50);
        let m = parse_stl(&bytes).unwrap();
        assert_eq!(m, cube);
    }

    #[test]
    fn binary_with_solid_header_is_binary() {
        let cube = Mesh::cuboid([0.0; 3], [10.0; 3]);
        let mut bytes = write_binary_stl(&cube);
        bytes[..12].copy_from_slice(b"solid binary");
        let m = parse_stl(&bytes).unwrap();
        assert_eq!(m.triangle_count(), 12);
    }

    #[test]
    fn truncated_binary_errors() {
        let mut bytes = write_binary_stl(&Mesh::cuboid([0.0; 3], [1.0; 3]));
        bytes.truncate(200);
        assert!(matches!(parse_stl(&bytes), Err(StlError::Truncated { .. })));
    }

    #[test]
    fn bad_ascii_errors() {
        // A whole facet is read before any of it is checked.
        let src = ASCII_TETRA.replacen("vertex 0 1 0", "vertex 0 nope 0", 1);
        assert!(matches!(parse_stl(src.as_bytes()), Err(StlError::Syntax { line: 5, .. })));
        let src = ASCII_TETRA.replacen("    endloop\n", "", 1);
        assert!(matches!(parse_stl(src.as_bytes()), Err(StlError::Syntax { .. })));
    }

    #[test]
    fn non_finite_coordinates() {
        let src = ASCII_TETRA.replacen("vertex 0 0 1", "vertex 0 0 inf", 1);
        assert_eq!(parse_stl(src.as_bytes()), Err(StlError::NonFinite { triangle: 2 }));
        // stl_read skips a facet with a NaN.
        let mut cube = Mesh::cuboid([0.0; 3], [1.0; 3]);
        cube.positions[30][1] = f32::NAN;
        assert_eq!(parse_stl(&write_binary_stl(&cube)).unwrap().triangle_count(), 11);
    }

    #[test]
    fn small_files_are_empty() {
        // stl_count_facets reads 128 bytes after the header to tell text from
        // binary, and calls shorter files empty.
        let facet = "solid x\nfacet normal 0 0 1\nouter loop\nvertex 0 0 nope\n";
        for src in ["solid empty\nendsolid empty\n", facet, ""] {
            assert!(parse_stl(src.as_bytes()).is_err(), "{src}");
        }
        assert_eq!(parse_stl(b"solid empty\nendsolid empty\n"), Err(StlError::Empty));
    }
}
