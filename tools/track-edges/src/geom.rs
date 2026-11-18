// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Polyline helpers in the map plane (`pos_x`, `pos_y`, metres).

use std::collections::HashMap;

pub type P = [f64; 2];

pub fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

pub fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

pub fn dist(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Normal pointing to the left of the direction of travel (the map plane is
/// seen from above and unmirrored).
pub fn left_normal(t: P) -> P {
    [-t[1], t[0]]
}

/// Total length of a polyline.
pub fn length(p: &[P]) -> f64 {
    p.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Resamples a polyline to points `spacing` metres apart along its length.
pub fn resample(p: &[P], spacing: f64) -> Vec<P> {
    let mut out = Vec::new();
    let Some(&first) = p.first() else {
        return out;
    };
    out.push(first);
    let mut need = spacing;
    for w in p.windows(2) {
        let seg = dist(w[0], w[1]);
        let mut at = 0.0;
        while seg - at >= need {
            at += need;
            let f = at / seg;
            out.push([
                w[0][0] + (w[1][0] - w[0][0]) * f,
                w[0][1] + (w[1][1] - w[0][1]) * f,
            ]);
            need = spacing;
        }
        need -= seg - at;
    }
    out
}

/// Unit direction of travel at each point of an evenly spaced polyline,
/// from the points `half_window` points before and after.
pub fn tangents(p: &[P], half_window: usize) -> Vec<P> {
    let n = p.len();
    (0..n)
        .map(|i| {
            let a = p[i.saturating_sub(half_window)];
            let b = p[(i + half_window).min(n - 1)];
            let d = sub(b, a);
            let l = d[0].hypot(d[1]).max(1e-9);
            [d[0] / l, d[1] / l]
        })
        .collect()
}

/// Nearest-point queries against a polyline (grid of segments).
pub struct Index<'a> {
    p: &'a [P],
    cell: f64,
    grid: HashMap<(i64, i64), Vec<usize>>,
}

/// Result of a nearest-point query.
pub struct Near {
    pub dist: f64,
    /// Segment index (from point `seg` to `seg + 1`)
    pub seg: usize,
    pub point: P,
}

impl<'a> Index<'a> {
    pub fn new(p: &'a [P]) -> Self {
        let cell = 10.0;
        let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for i in 0..p.len().saturating_sub(1) {
            let (a, b) = (p[i], p[i + 1]);
            let (x0, x1) = (a[0].min(b[0]), a[0].max(b[0]));
            let (y0, y1) = (a[1].min(b[1]), a[1].max(b[1]));
            for cx in key(x0, cell)..=key(x1, cell) {
                for cy in key(y0, cell)..=key(y1, cell) {
                    grid.entry((cx, cy)).or_default().push(i);
                }
            }
        }
        Self { p, cell, grid }
    }

    /// Nearest point of the polyline within `max` metres.
    pub fn nearest(&self, q: P, max: f64) -> Option<Near> {
        let r = (max / self.cell).ceil() as i64;
        let (cx, cy) = (key(q[0], self.cell), key(q[1], self.cell));
        let mut best: Option<Near> = None;
        for x in cx - r..=cx + r {
            for y in cy - r..=cy + r {
                for &i in self.grid.get(&(x, y)).map(Vec::as_slice).unwrap_or(&[]) {
                    let (a, b) = (self.p[i], self.p[i + 1]);
                    let ab = sub(b, a);
                    let t = (dot(sub(q, a), ab) / dot(ab, ab).max(1e-12)).clamp(0.0, 1.0);
                    let c = [a[0] + ab[0] * t, a[1] + ab[1] * t];
                    let d = dist(q, c);
                    if d <= max && best.as_ref().is_none_or(|b| d < b.dist) {
                        best = Some(Near {
                            dist: d,
                            seg: i,
                            point: c,
                        });
                    }
                }
            }
        }
        best
    }

    /// Direction of segment `seg`.
    pub fn direction(&self, seg: usize) -> P {
        let d = sub(self.p[seg + 1], self.p[seg]);
        let l = d[0].hypot(d[1]).max(1e-9);
        [d[0] / l, d[1] / l]
    }
}

fn key(v: f64, cell: f64) -> i64 {
    (v / cell).floor() as i64
}

/// Percentile (0–100) of unsorted values; NaN if empty.
pub fn percentile(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let i = ((p / 100.0) * (s.len() - 1) as f64).round() as usize;
    s[i]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_keeps_spacing() {
        let p = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        let r = resample(&p, 1.0);
        assert_eq!(r.len(), 21);
        assert!(dist(r[10], [10.0, 0.0]) < 1e-9);
        assert!(dist(r[20], [10.0, 10.0]) < 1e-9);
    }

    #[test]
    fn nearest_on_segment() {
        let p = [[0.0, 0.0], [100.0, 0.0]];
        let idx = Index::new(&p);
        let n = idx.nearest([50.0, 3.0], 10.0).unwrap();
        assert!((n.dist - 3.0).abs() < 1e-9);
        assert!(idx.nearest([50.0, 30.0], 10.0).is_none());
    }

    #[test]
    fn left_is_left() {
        // driving east, left is north
        assert_eq!(left_normal([1.0, 0.0]), [-0.0, 1.0]);
    }
}
