// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `turns`: a layout's turns and their sectors.
//!
//! - The turns come from the layout's geometry: the curvature of the centre
//!   line between the edges, with the thresholds of the app's corner
//!   detection (sy-analysis `corners.rs`). The geometry is the same for every
//!   car, so a kink taken flat out is a turn too.
//! - A turn's sector starts before the earliest braking or lift of all hot
//!   laps of the recordings (any game mapped to the layout), never before the
//!   apex of the turn before; it ends where the next one starts.
//! - Positions are stored, not distances: start lines differ between games.
//!   The turn numbers (T1, T2, …) count from a lap's start line and are
//!   worked out when a lap is shown.

use serde_json::json;

use crate::align::Rigid;
use crate::data::{self, Layout};
use crate::geom::{Index, P, dist, resample};
use crate::{LapInfo, files_of, load, required};

/// A turn needs a radius below this somewhere, metres (as `corners.rs`).
const TURN_RADIUS_M: f64 = 250.0;
/// A turn extends while the radius is below this, metres.
const EDGE_RADIUS_M: f64 = 500.0;
/// Bends in the same direction closer than this are one turn, metres.
const MERGE_GAP_M: f64 = 30.0;
/// Shorter bends are ignored, metres.
const MIN_LEN_M: f64 = 15.0;
/// Half width of the curvature smoothing, metres.
const SMOOTH_HALF_M: usize = 10;
/// The sector starts this far before braking, lifting or turning in, metres.
const APPROACH_MARGIN_M: usize = 10;
/// Gaps in braking up to this long still count as one braking, metres.
const BRAKE_GAP_M: usize = 5;
/// Brake pressure that counts as braking; throttle below `LIFT` is a lift.
const BRAKE_ON: f64 = 0.05;
const LIFT: f64 = 0.9;
/// Matching an existing turn: apexes closer than this, metres.
const SAME_TURN_M: f64 = 30.0;

/// A turn on the centre line (indices = metres along it).
#[derive(Debug, Clone, PartialEq)]
pub struct Bend {
    pub left_hand: bool,
    pub start: usize,
    pub apex: usize,
    /// last index of the turn
    pub end: usize,
    pub min_radius_m: f64,
}

/// The centre line between the edges, closed, a point every metre.
pub fn centre_line(layout: &Layout) -> Vec<P> {
    let left = resample(&layout.left, 1.0);
    let ri = Index::new(&layout.right);
    let mid: Vec<P> = left
        .iter()
        .filter_map(|&p| {
            ri.nearest(p, 60.0)
                .map(|n| [(p[0] + n.point[0]) / 2.0, (p[1] + n.point[1]) / 2.0])
        })
        .collect();
    resample(&mid, 1.0)
}

/// Signed curvature (1/m, positive = left-hand) at each point of a closed
/// line with a point every metre, smoothed.
pub fn curvature(c: &[P]) -> Vec<f64> {
    let n = c.len();
    let at = |i: isize| c[i.rem_euclid(n as isize) as usize];
    let heading: Vec<f64> = (0..n as isize)
        .map(|i| {
            let (a, b) = (at(i - 3), at(i + 3));
            (b[1] - a[1]).atan2(b[0] - a[0])
        })
        .collect();
    let raw: Vec<f64> = (0..n)
        .map(|i| {
            let (a, b) = (heading[(i + n - 1) % n], heading[(i + 1) % n]);
            let mut d = b - a;
            while d > std::f64::consts::PI {
                d -= std::f64::consts::TAU;
            }
            while d < -std::f64::consts::PI {
                d += std::f64::consts::TAU;
            }
            d / 2.0
        })
        .collect();
    let h = SMOOTH_HALF_M;
    (0..n)
        .map(|i| (0..=2 * h).map(|k| raw[(i + n + k - h) % n]).sum::<f64>() / (2 * h + 1) as f64)
        .collect()
}

/// The turns of a closed line from its curvature (indices into it).
pub fn find_bends(k: &[f64]) -> Vec<Bend> {
    let n = k.len();
    if n == 0 {
        return Vec::new();
    }
    // start at the straightest point, so no turn wraps around the start
    let s0 = (0..n)
        .min_by(|&a, &b| k[a].abs().total_cmp(&k[b].abs()))
        .unwrap_or(0);
    let kk = |j: usize| k[(s0 + j) % n];
    let edge = 1.0 / EDGE_RADIUS_M;
    let mut raw: Vec<(bool, usize, usize)> = Vec::new(); // left-hand, start, end (incl.), rotated
    let mut j = 0;
    while j < n {
        if kk(j).abs() <= edge {
            j += 1;
            continue;
        }
        let left_hand = kk(j) > 0.0;
        let start = j;
        while j + 1 < n && kk(j + 1).abs() > edge && (kk(j + 1) > 0.0) == left_hand {
            j += 1;
        }
        raw.push((left_hand, start, j));
        j += 1;
    }
    // bends in the same direction close together are one turn
    let mut merged: Vec<(bool, usize, usize)> = Vec::new();
    for r in raw {
        match merged.last_mut() {
            Some(m) if m.0 == r.0 && (r.1 - m.2) as f64 <= MERGE_GAP_M => m.2 = r.2,
            _ => merged.push(r),
        }
    }
    merged
        .into_iter()
        .filter_map(|(left_hand, a, b)| {
            let apex = (a..=b).max_by(|&x, &y| kk(x).abs().total_cmp(&kk(y).abs()))?;
            let max = kk(apex).abs();
            ((b - a + 1) as f64 >= MIN_LEN_M && max > 1.0 / TURN_RADIUS_M).then(|| Bend {
                left_hand,
                start: (s0 + a) % n,
                apex: (s0 + apex) % n,
                end: (s0 + b) % n,
                min_radius_m: 1.0 / max,
            })
        })
        .collect()
}

/// Metres from `from` forward to `to` on a closed line of length `n`.
fn ahead(from: usize, to: usize, n: usize) -> usize {
    (to + n - from) % n
}

/// For each turn: metres before its apex where this lap starts braking or
/// lifting for it, as the app's corner analysis measures it (`corners.rs`):
/// the braking that leads to the lap's slowest point in the turn (gaps up to
/// 5 m, no full throttle between them), and the last moment at full throttle
/// before that. `None` for a turn
/// taken flat out: no braking and full throttle from 50 m before the turn to
/// its end.
fn braking_before_apex(
    lap: &LapInfo,
    along: &[Option<usize>],
    bends: &[Bend],
    n: usize,
) -> Vec<Option<usize>> {
    let braking = |i: usize| lap.brake[i].is_finite() && lap.brake[i] >= BRAKE_ON;
    let full = |i: usize| !lap.throttle[i].is_finite() || lap.throttle[i] >= LIFT;
    bends
        .iter()
        .enumerate()
        .map(|(t, b)| {
            let prev_apex = bends[(t + bends.len() - 1) % bends.len()].apex;
            let to_end = ahead(prev_apex, b.end, n);
            let to_start = ahead(prev_apex, b.start, n);
            let to_apex = ahead(prev_apex, b.apex, n);
            // the lap's samples from the previous apex to the end of this
            // turn, in the order of the track (= the order of driving)
            let mut all: Vec<(usize, usize)> = (0..lap.pos.len())
                .filter_map(|i| along[i].map(|s| (ahead(prev_apex, s, n), i)))
                .filter(|&(d, _)| d > 0 && d <= to_end)
                .collect();
            all.sort_unstable();
            // braking and lifting for this turn happen before its apex; after
            // it, they are for the next turn
            let w: Vec<(usize, usize)> =
                all.iter().copied().filter(|&(d, _)| d <= to_apex).collect();
            // the slowest point in the turn
            let m = w
                .iter()
                .enumerate()
                .filter(|(_, (d, _))| *d >= to_start)
                .filter(|(_, (_, i))| lap.speed[*i].is_finite())
                .min_by(|a, b| lap.speed[a.1.1].total_cmp(&lap.speed[b.1.1]))?
                .0;
            // braking: the last stretch before it, short gaps allowed; it
            // belongs to this turn only if the car doesn't go back to full
            // throttle after it (trail braking out of the previous turn)
            let mut brake = None;
            if let Some(last) = (0..=m).rev().find(|&k| braking(w[k].1))
                && !(last..=m).any(|k| full(w[k].1) && !braking(w[k].1))
            {
                let mut start = last;
                let mut k = last;
                while k > 0 {
                    k -= 1;
                    if braking(w[k].1) {
                        start = k;
                    } else if w[start].0 - w[k].0 > BRAKE_GAP_M {
                        break;
                    }
                }
                brake = Some(start);
            }
            let from_50 = to_start.saturating_sub(50);
            let flat = brake.is_none()
                && all
                    .iter()
                    .filter(|(d, _)| *d >= from_50)
                    .all(|&(_, i)| full(i));
            if flat {
                return None;
            }
            // lift: after the last moment at full throttle before braking
            let until = brake.unwrap_or(m);
            let lift = (0..until)
                .rev()
                .find(|&k| full(w[k].1))
                .map(|k| k + 1)
                .filter(|&k| k < until);
            let first = match (brake, lift) {
                (Some(b), Some(l)) => b.min(l),
                (b, l) => b.or(l)?,
            };
            Some(to_apex - w[first].0)
        })
        .collect()
}

/// Laps to take the braking from: full laps, no out- or in-laps, within
/// 90 % of the fastest lap's average speed (no edge laps, no laps with a
/// trip off the track).
fn hot_laps(laps: &[LapInfo]) -> Vec<&LapInfo> {
    let avg = |l: &LapInfo| {
        l.speed.iter().filter(|v| v.is_finite()).sum::<f64>() / l.speed.len().max(1) as f64
    };
    let ok: Vec<&LapInfo> = laps
        .iter()
        .filter(|l| {
            !l.flags.out_lap && !l.flags.in_lap && !l.flags.incomplete && !l.flags.flashback
        })
        .collect();
    let best = ok.iter().map(|l| avg(l)).fold(0.0, f64::max);
    ok.into_iter().filter(|l| avg(l) >= 0.9 * best).collect()
}

fn slug_free(id: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == id) {
        return id.to_string();
    }
    (2..)
        .map(|k| format!("{id}-{k}"))
        .find(|c| !taken.contains(c))
        .expect("a free id")
}

pub fn turns(args: &[String]) -> Result<(), String> {
    let id: String = required(args, "--layout")?;
    data::check_id(&id)?;
    let dir = crate::data_dir(args)?;
    let mut layout = data::read_layout(&dir, &id)?;
    let games = data::read_games(&dir)?;
    let files = files_of(args);
    if files.is_empty() {
        return Err("give the recordings to take the braking points from".into());
    }

    let centre = centre_line(&layout);
    let n = centre.len();
    let k = curvature(&centre);
    let mut bends = find_bends(&k);
    // in the order of the layout (from its start line)
    bends.sort_by_key(|b| b.apex);
    if bends.is_empty() {
        return Err("no turns found".into());
    }
    let mut closed = centre.clone();
    closed.push(centre[0]);
    let ci = Index::new(&closed);

    // the earliest braking for each turn, in metres before its apex: per
    // recording (one car) the 75th percentile of its laps, so one stray lap
    // doesn't decide; over the recordings the earliest
    let mut earliest: Vec<Option<usize>> = vec![None; bends.len()];
    let mut braked: Vec<usize> = vec![0; bends.len()];
    let mut used = 0;
    for file in files {
        let r = load(vec![file.clone()])?;
        let mut per_turn: Vec<Vec<usize>> = vec![Vec::new(); bends.len()];
        for l in hot_laps(&r.laps) {
            let key = &r.sessions[l.session].track_key;
            let Some(entry) = games.get(key).filter(|e| e["layout"] == id.as_str()) else {
                continue;
            };
            let to_layout = Rigid {
                angle: entry["rotation_deg"].as_f64().unwrap_or(0.0).to_radians(),
                shift: [
                    entry["shift_m"][0].as_f64().unwrap_or(0.0),
                    entry["shift_m"][1].as_f64().unwrap_or(0.0),
                ],
            }
            .inverse();
            let along: Vec<Option<usize>> = l
                .pos
                .iter()
                .map(|&p| ci.nearest(to_layout.apply(p), 30.0).map(|m| m.seg % n))
                .collect();
            if along.iter().filter(|a| a.is_some()).count() < l.pos.len() * 9 / 10 {
                continue;
            }
            used += 1;
            for (t, d) in braking_before_apex(l, &along, &bends, n)
                .into_iter()
                .enumerate()
            {
                if let Some(d) = d {
                    braked[t] += 1;
                    per_turn[t].push(d);
                }
            }
        }
        for (t, mut ds) in per_turn.into_iter().enumerate() {
            if ds.is_empty() {
                continue;
            }
            ds.sort_unstable();
            let d = ds[(ds.len() - 1) * 3 / 4];
            earliest[t] = Some(earliest[t].map_or(d, |e: usize| e.max(d)));
        }
    }
    if used == 0 {
        return Err(format!(
            "no hot lap in the recordings is on a track mapped to layout {id}"
        ));
    }

    // keep the ids and names of turns found again
    let old: Vec<(P, String, String)> = layout
        .turns
        .iter()
        .filter_map(|t| {
            Some((
                [t["apex"][0].as_f64()?, t["apex"][1].as_f64()?],
                t["id"].as_str()?.to_string(),
                t["name"].as_str().unwrap_or("").to_string(),
            ))
        })
        .collect();
    let mut matched = vec![false; old.len()];
    let mut taken: Vec<String> = Vec::new();
    let mut out = Vec::new();
    println!("{} turns from {used} hot laps:", bends.len());
    println!("     along  id               name                  dir    radius  sector starts");
    for (t, b) in bends.iter().enumerate() {
        let prev_apex = bends[(t + bends.len() - 1) % bends.len()].apex;
        let to_start = ahead(b.start, b.apex, n);
        let before = earliest[t].unwrap_or(0).max(to_start) + APPROACH_MARGIN_M;
        let before = before.min(ahead(prev_apex, b.apex, n).saturating_sub(1));
        let sector_start = (b.apex + n - before) % n;

        let apex = centre[b.apex];
        let found = old
            .iter()
            .enumerate()
            .filter(|(i, o)| !matched[*i] && dist(o.0, apex) < SAME_TURN_M)
            .min_by(|a, b| dist(a.1.0, apex).total_cmp(&dist(b.1.0, apex)));
        let (tid, name) = match found {
            Some((i, o)) => {
                matched[i] = true;
                (o.1.clone(), o.2.clone())
            }
            None => (
                slug_free(&format!("turn-{:02}", t + 1), &taken),
                String::new(),
            ),
        };
        taken.push(tid.clone());
        let flat = braked[t] == 0;
        println!(
            "  {:>6} m  {:<16} {:<20}  {:<5} {:>5.0} m  {} m before the apex{}",
            b.apex,
            tid,
            name,
            if b.left_hand { "left" } else { "right" },
            b.min_radius_m,
            before,
            if flat {
                " (no lap braked or lifted: flat out)".to_string()
            } else {
                format!(" ({} of {used} laps braked or lifted)", braked[t])
            }
        );
        let r = |p: P| [data::round_to(p[0], 2), data::round_to(p[1], 2)];
        out.push(json!({
            "id": tid,
            "name": name,
            "direction": if b.left_hand { "left" } else { "right" },
            "start": r(centre[b.start]),
            "apex": r(apex),
            "end": r(centre[b.end]),
            "sector_start": r(centre[sector_start]),
            "min_radius_m": data::round_to(b.min_radius_m, 0),
        }));
    }
    for (i, o) in old.iter().enumerate() {
        if !matched[i] {
            println!("removed: {} {} (not found again)", o.1, o.2);
        }
    }
    layout.turns = out;
    println!("wrote {}", data::write_layout(&dir, &layout)?.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rectangle with rounded corners (radius 50 m), driven
    /// counter-clockwise: four left-hand turns.
    fn rounded_rectangle() -> Vec<P> {
        let mut p = Vec::new();
        let r = 50.0;
        let corners = [(400.0, 0.0), (400.0, 200.0), (0.0, 200.0), (0.0, 0.0)];
        for (k, (cx, cy)) in corners.iter().enumerate() {
            let a0 = -std::f64::consts::FRAC_PI_2 + k as f64 * std::f64::consts::FRAC_PI_2;
            for s in 0..=20 {
                let a = a0 + f64::from(s) / 20.0 * std::f64::consts::FRAC_PI_2;
                p.push([cx + r * a.cos(), cy + r * a.sin()]);
            }
        }
        p.push(p[0]);
        let mut l = resample(&p, 1.0);
        l.pop();
        l
    }

    #[test]
    fn finds_the_four_turns() {
        let c = rounded_rectangle();
        let bends = find_bends(&curvature(&c));
        assert_eq!(bends.len(), 4, "{bends:?}");
        for b in &bends {
            assert!(b.left_hand);
            assert!((b.min_radius_m - 50.0).abs() < 10.0, "{b:?}");
        }
    }

    #[test]
    fn distance_ahead_wraps() {
        assert_eq!(ahead(90, 10, 100), 20);
        assert_eq!(ahead(10, 90, 100), 80);
    }
}
