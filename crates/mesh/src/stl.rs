//! Binary and ASCII STL reader.

use crate::Mesh;
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum StlError {
    /// Fewer bytes than the header and triangle count claim.
    Truncated { expected: usize, actual: usize },
    /// ASCII STL with a malformed line.
    Syntax { line: usize, message: String },
    /// The file parsed but contains no triangles.
    Empty,
    /// A vertex coordinate is infinite or NaN (1-based triangle number).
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
                write!(f, "triangle {triangle} has an infinite or NaN coordinate")
            }
        }
    }
}

impl std::error::Error for StlError {}

const HEADER_LEN: usize = 80;
const TRI_LEN: usize = 50;

/// Parses STL bytes, detecting binary vs ASCII.
///
/// Many binary exporters write `solid` at the start of the 80-byte header, so
/// the size implied by the triangle count wins over the `solid` keyword.
pub fn parse_stl(bytes: &[u8]) -> Result<Mesh, StlError> {
    let mesh = if is_binary(bytes) {
        parse_binary(bytes)?
    } else {
        parse_ascii(bytes)?
    };
    if mesh.is_empty() {
        return Err(StlError::Empty);
    }
    if let Some(i) = mesh.positions.iter().position(|p| !p.iter().all(|c| c.is_finite())) {
        return Err(StlError::NonFinite { triangle: i / 3 + 1 });
    }
    Ok(mesh)
}

fn is_binary(bytes: &[u8]) -> bool {
    if bytes.len() >= HEADER_LEN + 4 {
        let n = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
        if HEADER_LEN + 4 + n.saturating_mul(TRI_LEN) == bytes.len() {
            return true;
        }
    }
    let head = &bytes[..bytes.len().min(512)];
    let trimmed = head.iter().skip_while(|b| b.is_ascii_whitespace());
    let starts_solid = trimmed
        .take(5)
        .copied()
        .collect::<Vec<u8>>()
        .eq_ignore_ascii_case(b"solid");
    // Not `solid ...`, or contains non-text bytes: treat as binary.
    !starts_solid || head.contains(&0)
}

fn parse_binary(bytes: &[u8]) -> Result<Mesh, StlError> {
    if bytes.len() < HEADER_LEN + 4 {
        return Err(StlError::Truncated {
            expected: HEADER_LEN + 4,
            actual: bytes.len(),
        });
    }
    let n = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
    let expected = HEADER_LEN + 4 + n * TRI_LEN;
    if bytes.len() < expected {
        return Err(StlError::Truncated {
            expected,
            actual: bytes.len(),
        });
    }
    let f = |o: usize| f32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let v = |o: usize| [f(o), f(o + 4), f(o + 8)];
    let mut mesh = Mesh {
        positions: Vec::with_capacity(n * 3),
        normals: Vec::with_capacity(n),
    };
    for i in 0..n {
        let o = HEADER_LEN + 4 + i * TRI_LEN;
        // Skip the stored normal (often zero or wrong); recompute from winding.
        mesh.push_triangle(v(o + 12), v(o + 24), v(o + 36));
    }
    Ok(mesh)
}

fn parse_ascii(bytes: &[u8]) -> Result<Mesh, StlError> {
    let text = String::from_utf8_lossy(bytes);
    let mut mesh = Mesh::new();
    let mut verts: Vec<[f32; 3]> = Vec::with_capacity(3);
    for (idx, line) in text.lines().enumerate() {
        let mut words = line.split_whitespace();
        let Some(keyword) = words.next() else { continue };
        match keyword.to_ascii_lowercase().as_str() {
            "vertex" => {
                let mut p = [0.0f32; 3];
                for c in &mut p {
                    let w = words.next().ok_or_else(|| StlError::Syntax {
                        line: idx + 1,
                        message: "vertex needs three coordinates".into(),
                    })?;
                    *c = w.parse().map_err(|_| StlError::Syntax {
                        line: idx + 1,
                        message: format!("bad number {w:?}"),
                    })?;
                }
                verts.push(p);
            }
            "outer" => verts.clear(),
            "endloop" => {
                if verts.len() != 3 {
                    return Err(StlError::Syntax {
                        line: idx + 1,
                        message: format!("facet has {} vertices, expected 3", verts.len()),
                    });
                }
                mesh.push_triangle(verts[0], verts[1], verts[2]);
                verts.clear();
            }
            _ => {}
        }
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
        let src = "solid x\nfacet normal 0 0 1\nouter loop\nvertex 0 0 nope\n";
        assert!(matches!(parse_stl(src.as_bytes()), Err(StlError::Syntax { line: 4, .. })));
        let src = "solid x\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nendloop\n";
        assert!(matches!(parse_stl(src.as_bytes()), Err(StlError::Syntax { .. })));
    }

    #[test]
    fn non_finite_coordinates_error() {
        let src = ASCII_TETRA.replacen("vertex 0 0 1", "vertex 0 0 inf", 1);
        assert_eq!(parse_stl(src.as_bytes()), Err(StlError::NonFinite { triangle: 2 }));
        let mut cube = Mesh::cuboid([0.0; 3], [1.0; 3]);
        cube.positions[30][1] = f32::NAN;
        assert_eq!(parse_stl(&write_binary_stl(&cube)), Err(StlError::NonFinite { triangle: 11 }));
    }

    #[test]
    fn empty_errors() {
        assert_eq!(parse_stl(b"solid empty\nendsolid empty\n"), Err(StlError::Empty));
        assert!(parse_stl(&[]).is_err());
    }
}
