//! Independent checks of Classic wall fitting, before speed-band splits.
//! The regular subsequence audit still runs on all retained source edges.
//! Rebuild every replacement from its declared interval and reject motion
//! outside those intervals or a change to winding, loop IDs or attributes.
use slicer::{Point, WallContours, WallPaths};
use std::ops::Range;

fn track(ring: &[Point], edges: Range<usize>) -> Result<Vec<(f64, [f64; 2])>, String> {
    if edges.is_empty() || edges.end > ring.len() {
        return Err("Invalid wall fit interval".into());
    }
    let mut result = Vec::new();
    let mut distance = 0.;
    let mut prev = ring[edges.start];
    for i in edges.start..=edges.end {
        let p = ring[i % ring.len()];
        if i != edges.start && prev == p {
            return Err("Zero length in wall curve".into());
        }
        distance += ((p[0] - prev[0]) as f64).hypot((p[1] - prev[1]) as f64);
        result.push((distance, p.map(|x| x as f64)));
        prev = p;
    }
    Ok(result)
}

fn deviation(a: &[(f64, [f64; 2])], b: &[(f64, [f64; 2])]) -> Result<f64, String> {
    let len = a.last().unwrap().0;
    let new = b.last().unwrap().0;
    if a[0].1 != b[0].1
        || a.last().unwrap().1 != b.last().unwrap().1
        || (new - len).abs() >= len * 0.05
    {
        return Err("Wall fit changed endpoints or length".into());
    }
    // Between consecutive knots of either normalized distance table
    // both positions vary linearly. Their maximum separation is at a knot.
    let mut worst = 0.0_f64;
    for (p, q, scale) in [(a, b, new / len), (b, a, len / new)] {
        for &(s, [x, y]) in p {
            let at = s * scale;
            let k = q.partition_point(|(d, _)| *d < at).clamp(1, q.len() - 1);
            let (lo, [u, v]) = q[k - 1];
            let (hi, [r, t]) = q[k];
            let f = ((at - lo) / (hi - lo)).clamp(0., 1.);
            worst = worst.max((x - u - f * (r - u)).hypot(y - v - f * (t - v)));
        }
    }
    Ok(worst)
}

fn winding(ring: &[Point]) -> i128 {
    ring.iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(p, q)| i128::from(p[0]) * i128::from(q[1]) - i128::from(p[1]) * i128::from(q[0]))
        .sum::<i128>()
        .signum()
}

pub(super) fn check(raw: &WallPaths, fits: &WallContours, out: &WallPaths) -> Result<f64, String> {
    let mut curves = fits.curves.iter().peekable();
    if out.loops.len() != raw.loops.len() || fits.retained.loops.len() != raw.loops.len() {
        return Err("Wall loop count changed during fitting".into());
    }
    let mut worst = 0.0_f64;
    for (id, (wall, path)) in raw.loops.iter().zip(&out.loops).enumerate() {
        if wall.depth != path.depth
            || wall.width_um != path.width_um
            || path.points.len() < 3
            || winding(&wall.points) != winding(&path.points)
        {
            return Err("Wall fit changed loop attributes".into());
        }
        let base = &fits.retained.loops[id].points;
        let mut cursor = 0;
        let mut source = 0;
        let mut printed = 0;
        while let Some(c) = curves.next_if(|c| c.wall == id) {
            let a = track(&wall.points, c.source.clone())?;
            let b = track(&path.points, c.output.clone())?;
            // Original short facets may survive. No newly added chord
            // should be shorter than the minimum wall subdivision.
            if b.array_windows().any(|[a, b]| b.0 - a.0 < 100. - 1e-8) {
                return Err("New wall chord shorter than 0.1 mm".into());
            }
            if c.source.start < source || c.output.start < printed {
                return Err("Overlapping fit intervals".into());
            }
            worst = worst.max(deviation(&a, &b)?);
            let before = c.output.start - printed;
            if base.get(cursor..cursor + before) != Some(&path.points[printed..c.output.start])
                || base.get(cursor + before) != Some(&wall.points[c.source.start])
            {
                return Err("Wall changed outside a fitted interval".into());
            }
            cursor += before + 1;
            source = c.source.end;
            while cursor < base.len() && base[cursor] != wall.points[source % wall.points.len()] {
                cursor += 1;
            }
            if base[cursor % base.len()] != wall.points[source % wall.points.len()] {
                return Err("Fit omitted its retained endpoint".into());
            }
            printed = c.output.end;
        }
        if base[cursor..] != path.points[printed..] {
            return Err("Unaccounted wall movement".into());
        }
    }
    if curves.next().is_some() {
        return Err("Unaccounted curve".into());
    }
    Ok(worst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_both_distance_tables_including_the_closing_edge() {
        let arc = [[0, 0], [1000, 0], [1000, 1000], [0, 1000], [12, 500]];
        let baseline = track(&arc[..4], 3..4).unwrap();
        let bowed = track(&arc, 3..5).unwrap();
        assert_eq!(deviation(&baseline, &bowed).unwrap(), 12.);
        assert_eq!(deviation(&bowed, &baseline).unwrap(), 12.);
        assert!(deviation(&track(&arc, 3..4).unwrap(), &baseline).is_err());
        assert!(track(&arc, 0..6).is_err());
        assert!(track(&[[1, 25]; 2], 0..2).is_err());
    }
}
