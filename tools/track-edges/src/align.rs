// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Rigid alignment (rotation + shift, no scaling, no mirroring) of driven
//! edges onto a reference track's edges. Games that model the same layout
//! differ by their coordinate system only (F1 25 vs LMU at Silverstone:
//! 0.8° and 46 m, scale 0.9998).

use crate::geom::{Index, P, dist, percentile, resample};

/// Rotation (radians, counter-clockwise) followed by a shift.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rigid {
    pub angle: f64,
    pub shift: P,
}

impl Rigid {
    pub fn apply(&self, p: P) -> P {
        let (s, c) = self.angle.sin_cos();
        [
            c * p[0] - s * p[1] + self.shift[0],
            s * p[0] + c * p[1] + self.shift[1],
        ]
    }

    pub fn inverse(&self) -> Self {
        let back = Rigid {
            angle: -self.angle,
            shift: [0.0, 0.0],
        }
        .apply(self.shift);
        Rigid {
            angle: -self.angle,
            shift: [-back[0], -back[1]],
        }
    }
}

fn centroid(p: &[P]) -> P {
    let n = p.len().max(1) as f64;
    let s = p.iter().fold([0.0, 0.0], |a, q| [a[0] + q[0], a[1] + q[1]]);
    [s[0] / n, s[1] / n]
}

/// Least-squares rigid transform mapping `src[i]` onto `dst[i]`.
pub fn fit(src: &[P], dst: &[P]) -> Rigid {
    let (cs, cd) = (centroid(src), centroid(dst));
    let (mut sxx, mut sxy) = (0.0, 0.0);
    for (a, b) in src.iter().zip(dst) {
        let (a, b) = ([a[0] - cs[0], a[1] - cs[1]], [b[0] - cd[0], b[1] - cd[1]]);
        sxx += a[0] * b[0] + a[1] * b[1];
        sxy += a[0] * b[1] - a[1] * b[0];
    }
    let angle = sxy.atan2(sxx);
    let r = Rigid {
        angle,
        shift: [0.0, 0.0],
    }
    .apply(cs);
    Rigid {
        angle,
        shift: [cd[0] - r[0], cd[1] - r[1]],
    }
}

/// One side to match: driven edge (this game) and the reference's edge on
/// the same side.
#[derive(Clone, Copy)]
pub struct Pair<'a> {
    pub driven: &'a [P],
    pub reference: &'a [P],
}

/// Finds the transform from the driven edges' plane to the reference's.
/// The driven edges must be full laps (the start is found from their
/// centre, and the rotation by trying every degree).
pub fn align(pairs: &[Pair<'_>]) -> Rigid {
    // coarse: centroids on top of each other, every whole degree
    let drv: Vec<Vec<P>> = pairs.iter().map(|p| resample(p.driven, 20.0)).collect();
    let refs: Vec<Vec<P>> = pairs.iter().map(|p| resample(p.reference, 5.0)).collect();
    let cd = centroid(&drv.concat());
    let cr = centroid(&refs.concat());
    let mut best = (
        f64::MAX,
        Rigid {
            angle: 0.0,
            shift: [0.0, 0.0],
        },
    );
    for deg in 0..360 {
        let angle = f64::from(deg).to_radians();
        let r = Rigid {
            angle,
            shift: [0.0, 0.0],
        }
        .apply(cd);
        let t = Rigid {
            angle,
            shift: [cr[0] - r[0], cr[1] - r[1]],
        };
        let mut sum = 0.0;
        for (d, r) in drv.iter().zip(&refs) {
            for &p in d {
                let q = t.apply(p);
                sum += r.iter().map(|&x| dist(q, x)).fold(f64::MAX, f64::min);
            }
        }
        if sum < best.0 {
            best = (sum, t);
        }
    }
    // fine: iterative closest points, dropping the worst 5 %
    let mut t = best.1;
    let idx: Vec<Index<'_>> = pairs.iter().map(|p| Index::new(p.reference)).collect();
    let drv: Vec<Vec<P>> = pairs.iter().map(|p| resample(p.driven, 2.0)).collect();
    for _ in 0..200 {
        let mut matches = Vec::new();
        for (d, ix) in drv.iter().zip(&idx) {
            for &p in d {
                if let Some(n) = ix.nearest(t.apply(p), 40.0) {
                    matches.push((p, n.point, n.dist));
                }
            }
        }
        let ds: Vec<f64> = matches.iter().map(|m| m.2).collect();
        let cut = percentile(&ds, 95.0);
        let (src, dst): (Vec<P>, Vec<P>) = matches
            .iter()
            .filter(|m| m.2 <= cut)
            .map(|m| (m.0, m.1))
            .unzip();
        if src.len() < 10 {
            break;
        }
        let next = fit(&src, &dst);
        let moved = (next.angle - t.angle).abs() * 3000.0 + dist(next.shift, t.shift);
        t = next;
        if moved < 1e-4 {
            break;
        }
    }
    t
}

/// A closed line started at the point nearest to `start`.
pub fn start_at(line: &[P], start: P) -> Vec<P> {
    let Some(i) =
        (0..line.len()).min_by(|&a, &b| dist(line[a], start).total_cmp(&dist(line[b], start)))
    else {
        return Vec::new();
    };
    line[i..].iter().chain(&line[..i]).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rounded, irregular closed track with points 1 m apart.
    fn track(offset: f64) -> Vec<P> {
        let pts: Vec<P> = (0..2000)
            .map(|i| {
                let a = f64::from(i) / 2000.0 * std::f64::consts::TAU;
                let r = 400.0 + 120.0 * (3.0 * a).sin() + 40.0 * (5.0 * a).cos() + offset;
                [r * a.cos() * 1.3, r * a.sin()]
            })
            .collect();
        resample(&pts, 1.0)
    }

    #[test]
    fn inverse_undoes() {
        let t = Rigid {
            angle: 0.3,
            shift: [12.0, -40.0],
        };
        let p = t.inverse().apply(t.apply([5.0, 7.0]));
        assert!(dist(p, [5.0, 7.0]) < 1e-9);
    }

    #[test]
    fn finds_rotation_and_shift() {
        let (left, right) = (track(7.0), track(-7.0));
        let truth = Rigid {
            angle: 1.2,
            shift: [250.0, -80.0],
        };
        // the "driven" edge is the reference in another plane, started elsewhere
        let driven: Vec<P> = start_at(&left, left[700])
            .iter()
            .map(|&p| truth.inverse().apply(p))
            .collect();
        let t = align(&[Pair {
            driven: &driven,
            reference: &left,
        }]);
        assert!((t.angle - truth.angle).abs() < 1e-3, "{t:?}");
        assert!(dist(t.shift, truth.shift) < 0.5, "{t:?}");
        // the other side follows
        let back: Vec<P> = right.iter().map(|&p| t.inverse().apply(p)).collect();
        let expect: Vec<P> = right.iter().map(|&p| truth.inverse().apply(p)).collect();
        assert!(back.iter().zip(&expect).all(|(a, b)| dist(*a, *b) < 0.5));
    }
}
