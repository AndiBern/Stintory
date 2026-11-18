// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `turns`: a layout's turns and their sectors.
//!
//! - The turns come from the layout's geometry: the curvature of the centre
//!   line between the edges, with the thresholds of the app's turn
//!   detection (sy-analysis `turns.rs`). The geometry is the same for every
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
use crate::geom::{Index, P, resample};
use crate::{LapInfo, Recording, files_of, load, required};

/// A turn needs a radius below this somewhere, metres (as `turns.rs`).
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
/// lifting for it, as the app's turn analysis measures it (`turns.rs`):
/// the braking that leads to the lap's slowest point in the turn (gaps up to
/// 5 m, no full throttle between them), and the last moment at full throttle
/// before that. `None` for a turn taken flat out: no braking and full
/// throttle from 50 m before the turn to its end.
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

/// Metres between two points of a closed line, either way round.
pub fn apart(a: usize, b: usize, n: usize) -> usize {
    ahead(a, b, n).min(ahead(b, a, n))
}

/// True if `i` lies on the stretch from `from` forward to `to`.
pub fn within(from: usize, to: usize, i: usize, n: usize) -> bool {
    ahead(from, i, n) <= ahead(from, to, n)
}

/// The rotation and shift from a layout's coordinates to a game's (its
/// entry in games.json).
pub fn to_game(entry: &serde_json::Value) -> Rigid {
    Rigid {
        angle: entry["rotation_deg"].as_f64().unwrap_or(0.0).to_radians(),
        shift: [
            entry["shift_m"][0].as_f64().unwrap_or(0.0),
            entry["shift_m"][1].as_f64().unwrap_or(0.0),
        ],
    }
}

/// The layout's centre line with what the turns need of it.
pub struct Centre {
    /// closed, a point every metre, in the layout's coordinates
    pub points: Vec<P>,
    /// signed curvature at each point (1/m, + = left-hand)
    pub k: Vec<f64>,
    /// `points` with the first point again at the end
    closed: Vec<P>,
}

impl Centre {
    pub fn new(layout: &Layout) -> Self {
        let points = centre_line(layout);
        let k = curvature(&points);
        let mut closed = points.clone();
        if let Some(&p) = points.first() {
            closed.push(p);
        }
        Self { points, k, closed }
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Nearest-point queries (index = metres along the line).
    pub fn index(&self) -> Index<'_> {
        Index::new(&self.closed)
    }

    /// The point of the line nearest to `p` (layout coordinates).
    pub fn at(&self, ix: &Index<'_>, p: P) -> Option<usize> {
        ix.nearest(p, 40.0).map(|m| m.seg % self.len())
    }

    /// The smallest radius from `start` to `end`.
    pub fn min_radius(&self, start: usize, end: usize) -> f64 {
        let n = self.len();
        let mut max = 0.0f64;
        let mut i = start;
        loop {
            max = max.max(self.k[i].abs());
            if i == end {
                break;
            }
            i = (i + 1) % n;
        }
        if max > 0.0 { 1.0 / max } else { f64::INFINITY }
    }

    /// Where a turn with its apex at `apex` starts and ends: as far as the
    /// bend goes (radius below 500 m, same direction), at most to the turns
    /// before and after; 15 m each way on a straight.
    pub fn extent(
        &self,
        apex: usize,
        prev_apex: Option<usize>,
        next_apex: Option<usize>,
    ) -> (usize, usize) {
        let n = self.len();
        let edge = 1.0 / EDGE_RADIUS_M;
        let k0 = self.k[apex];
        if k0.abs() <= edge {
            return (
                (apex + n - MIN_LEN_M as usize) % n,
                (apex + MIN_LEN_M as usize) % n,
            );
        }
        let same = |i: usize| self.k[i].abs() > edge && (self.k[i] > 0.0) == (k0 > 0.0);
        let (mut start, mut end) = (apex, apex);
        for _ in 0..n / 2 {
            let p = (start + n - 1) % n;
            if !same(p) || prev_apex == Some(p) {
                break;
            }
            start = p;
        }
        for _ in 0..n / 2 {
            let q = (end + 1) % n;
            if !same(q) || next_apex == Some(q) {
                break;
            }
            end = q;
        }
        (start, end)
    }
}

/// A turn as stored: a bend on the centre line with its id and name.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnDef {
    pub id: String,
    pub name: String,
    pub bend: Bend,
    /// Set by hand in the viewer: `turns` keeps it as it is
    pub manual: bool,
    /// The sector start, if known (index on the centre line)
    pub sector: Option<usize>,
    /// The sector start was set by hand: kept as it is
    pub sector_manual: bool,
}

impl TurnDef {
    /// The stored turns of a layout, on its centre line.
    pub fn read(layout: &Layout, c: &Centre) -> Vec<Self> {
        let ix = c.index();
        let pt = |v: &serde_json::Value| -> Option<P> { Some([v[0].as_f64()?, v[1].as_f64()?]) };
        let mut out: Vec<Self> = layout
            .turns
            .iter()
            .filter_map(|t| {
                let at = |k: &str| pt(&t[k]).and_then(|p| c.at(&ix, p));
                let (start, apex, end) = (at("start")?, at("apex")?, at("end")?);
                Some(Self {
                    id: t["id"].as_str()?.to_string(),
                    name: t["name"].as_str().unwrap_or("").to_string(),
                    bend: Bend {
                        left_hand: t["direction"] == "left",
                        start,
                        apex,
                        end,
                        min_radius_m: c.min_radius(start, end),
                    },
                    manual: t["manual"].as_bool().unwrap_or(false),
                    sector: at("sector_start"),
                    sector_manual: t["sector_manual"].as_bool().unwrap_or(false),
                })
            })
            .collect();
        out.sort_by_key(|t| t.bend.apex);
        out
    }

    /// The turn as stored in the layout file, with its sector start.
    pub fn to_json(&self, c: &Centre, sector: usize) -> serde_json::Value {
        let r = |i: usize| {
            let p = c.points[i];
            [data::round_to(p[0], 2), data::round_to(p[1], 2)]
        };
        let b = &self.bend;
        let mut v = json!({
            "id": self.id,
            "name": self.name,
            "direction": if b.left_hand { "left" } else { "right" },
            "start": r(b.start),
            "apex": r(b.apex),
            "end": r(b.end),
            "sector_start": r(sector),
            "min_radius_m": if b.min_radius_m.is_finite() {
                json!(data::round_to(b.min_radius_m, 0))
            } else {
                json!(null)
            },
        });
        if self.manual {
            v["manual"] = json!(true);
        }
        if self.sector_manual {
            v["sector_manual"] = json!(true);
        }
        v
    }
}

/// Turns (sorted by apex) whose stretches overlap share the part between
/// their apexes: the boundary is its straightest point.
pub fn share_overlaps(turns: &mut [TurnDef], c: &Centre) {
    let (m, n) = (turns.len(), c.len());
    if m < 2 {
        return;
    }
    for i in 0..m {
        let j = (i + 1) % m;
        let (a, b) = (turns[i].bend.clone(), turns[j].bend.clone());
        let gap = ahead(a.apex, b.apex, n);
        let overlap = ahead(a.apex, b.start, n) <= ahead(a.apex, a.end, n)
            || ahead(b.start, b.apex, n) >= gap
            || ahead(a.apex, a.end, n) >= gap;
        if !overlap {
            continue;
        }
        let boundary = if gap <= 1 {
            b.apex
        } else {
            (1..gap)
                .map(|d| (a.apex + d) % n)
                .min_by(|&x, &y| c.k[x].abs().total_cmp(&c.k[y].abs()))
                .unwrap_or(b.apex)
        };
        turns[i].bend.end = (boundary + n - 1) % n;
        if boundary == a.apex {
            turns[i].bend.end = a.apex;
        }
        turns[j].bend.start = boundary;
    }
}

/// For each turn, the earliest braking or lift for it in metres before its
/// apex, from the hot laps of the recordings: per recording (one car) the
/// 75th percentile of its laps, so one stray lap doesn't decide; over the
/// recordings the earliest. `to_layout` gives a track's transform into the
/// layout's coordinates (None: not this layout). Also returns how many laps
/// braked or lifted for each turn, and how many laps were used.
pub fn earliest_braking(
    turns: &[TurnDef],
    c: &Centre,
    recordings: &[&Recording],
    to_layout: &dyn Fn(&str) -> Option<Rigid>,
) -> (Vec<Option<usize>>, Vec<usize>, usize) {
    let n = c.len();
    let ix = c.index();
    let bends: Vec<Bend> = turns.iter().map(|t| t.bend.clone()).collect();
    let mut earliest: Vec<Option<usize>> = vec![None; bends.len()];
    let mut braked: Vec<usize> = vec![0; bends.len()];
    let mut used = 0;
    if bends.is_empty() {
        return (earliest, braked, used);
    }
    for r in recordings {
        let mut per_turn: Vec<Vec<usize>> = vec![Vec::new(); bends.len()];
        for l in hot_laps(&r.laps) {
            let Some(t) = to_layout(&r.sessions[l.session].track_key) else {
                continue;
            };
            let along: Vec<Option<usize>> = l
                .pos
                .iter()
                .map(|&p| ix.nearest(t.apply(p), 30.0).map(|m| m.seg % n))
                .collect();
            if along.iter().filter(|a| a.is_some()).count() < l.pos.len() * 9 / 10 {
                continue;
            }
            used += 1;
            for (i, d) in braking_before_apex(l, &along, &bends, n)
                .into_iter()
                .enumerate()
            {
                if let Some(d) = d {
                    braked[i] += 1;
                    per_turn[i].push(d);
                }
            }
        }
        for (i, mut ds) in per_turn.into_iter().enumerate() {
            if ds.is_empty() {
                continue;
            }
            ds.sort_unstable();
            let d = ds[(ds.len() - 1) * 3 / 4];
            earliest[i] = Some(earliest[i].map_or(d, |e: usize| e.max(d)));
        }
    }
    (earliest, braked, used)
}

/// Where a turn's sector starts: 10 m before the earliest braking or lift
/// (or before the turn starts, if that is earlier), not before the apex of
/// the turn before. Returns the index and the metres before the apex.
pub fn sector_start(
    b: &Bend,
    prev_apex: usize,
    earliest: Option<usize>,
    n: usize,
) -> (usize, usize) {
    let to_start = ahead(b.start, b.apex, n);
    let before = earliest.unwrap_or(0).max(to_start) + APPROACH_MARGIN_M;
    let before = before.min(ahead(prev_apex, b.apex, n).saturating_sub(1));
    ((b.apex + n - before) % n, before)
}

/// The sector starts of all turns (sorted by apex): set by hand ones and
/// stored ones that still lie between the turn and the one before are kept
/// unless `recompute`; the others come from `earliest`.
pub fn sector_starts(
    turns: &[TurnDef],
    earliest: &[Option<usize>],
    n: usize,
    recompute: bool,
) -> Vec<(usize, usize)> {
    turns
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let prev_apex = turns[(i + turns.len() - 1) % turns.len()].bend.apex;
            let fits = |s: usize| s != prev_apex && within(prev_apex, t.bend.apex, s, n);
            match t.sector {
                Some(s) if fits(s) && (t.sector_manual || !recompute) => {
                    (s, ahead(s, t.bend.apex, n))
                }
                _ => sector_start(&t.bend, prev_apex, earliest[i], n),
            }
        })
        .collect()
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

    let c = Centre::new(&layout);
    let n = c.len();
    let ix = c.index();
    let old = TurnDef::read(&layout, &c);
    let manual: Vec<TurnDef> = old.iter().filter(|t| t.manual).cloned().collect();
    let removed: Vec<usize> = layout
        .turns_removed
        .iter()
        .filter_map(|&p| c.at(&ix, p))
        .collect();

    // detected turns, except where turns were set or deleted by hand
    let mut detected: Vec<Bend> = find_bends(&c.k)
        .into_iter()
        .filter(|b| {
            !manual.iter().any(|m| {
                within(m.bend.start, m.bend.end, b.apex, n)
                    || apart(m.bend.apex, b.apex, n) < SAME_TURN_M as usize
            }) && !removed
                .iter()
                .any(|&r| apart(r, b.apex, n) < SAME_TURN_M as usize)
        })
        .collect();
    // … and not overlapping a turn set by hand
    for b in &mut detected {
        for m in &manual {
            if within(m.bend.start, m.bend.end, b.start, n) {
                b.start = (m.bend.end + 1) % n;
            }
            if within(m.bend.start, m.bend.end, b.end, n) {
                b.end = (m.bend.start + n - 1) % n;
            }
        }
    }

    // keep the ids and names of detected turns found again
    let auto_old: Vec<&TurnDef> = old.iter().filter(|t| !t.manual).collect();
    let mut matched = vec![false; auto_old.len()];
    let mut taken: Vec<String> = manual.iter().map(|t| t.id.clone()).collect();
    let mut all: Vec<TurnDef> = manual.clone();
    detected.sort_by_key(|b| b.apex);
    for (k, b) in detected.into_iter().enumerate() {
        let found = auto_old
            .iter()
            .enumerate()
            .filter(|(i, o)| !matched[*i] && apart(o.bend.apex, b.apex, n) < SAME_TURN_M as usize)
            .min_by_key(|(_, o)| apart(o.bend.apex, b.apex, n));
        let (tid, name, sector) = match found {
            Some((i, o)) => {
                matched[i] = true;
                (
                    o.id.clone(),
                    o.name.clone(),
                    o.sector.filter(|_| o.sector_manual),
                )
            }
            None => (
                slug_free(&format!("turn-{:02}", k + 1), &taken),
                String::new(),
                None,
            ),
        };
        let sector_manual = sector.is_some();
        taken.push(tid.clone());
        all.push(TurnDef {
            id: tid,
            name,
            bend: b,
            manual: false,
            sector,
            sector_manual,
        });
    }
    all.sort_by_key(|t| t.bend.apex);
    if all.is_empty() {
        return Err("no turns found".into());
    }

    let mut recordings = Vec::new();
    for file in files {
        recordings.push(load(vec![file])?);
    }
    let to_layout = |key: &str| {
        games
            .get(key)
            .filter(|e| e["layout"] == id.as_str())
            .map(|e| to_game(e).inverse())
    };
    let refs: Vec<&Recording> = recordings.iter().collect();
    let (earliest, braked, used) = earliest_braking(&all, &c, &refs, &to_layout);
    if used == 0 {
        return Err(format!(
            "no hot lap in the recordings is on a track mapped to layout {id}"
        ));
    }
    let sectors = sector_starts(&all, &earliest, n, true);

    println!("{} turns from {used} hot laps:", all.len());
    println!("     along  id               name                  dir    radius  sector starts");
    let mut out = Vec::new();
    for (i, t) in all.iter().enumerate() {
        let b = &t.bend;
        let (sector, before) = sectors[i];
        println!(
            "  {:>6} m  {:<16} {:<20}  {:<5} {:>5.0} m  {} m before the apex{}{}",
            b.apex,
            t.id,
            t.name,
            if b.left_hand { "left" } else { "right" },
            b.min_radius_m,
            before,
            if t.sector_manual {
                " (set by hand)".to_string()
            } else if braked[i] == 0 {
                " (no lap braked or lifted: flat out)".to_string()
            } else {
                format!(" ({} of {used} laps braked or lifted)", braked[i])
            },
            if t.manual { ", turn set by hand" } else { "" }
        );
        out.push(t.to_json(&c, sector));
    }
    for (i, o) in auto_old.iter().enumerate() {
        if !matched[i] {
            println!("removed: {} {} (not found again)", o.id, o.name);
        }
    }
    layout.turns = out;
    println!("wrote {}", data::write_layout(&dir, &layout)?.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rectangle with rounded turns (radius 50 m), driven
    /// counter-clockwise: four left-hand turns.
    fn rounded_rectangle() -> Vec<P> {
        let mut p = Vec::new();
        let r = 50.0;
        let turns = [(400.0, 0.0), (400.0, 200.0), (0.0, 200.0), (0.0, 0.0)];
        for (k, (cx, cy)) in turns.iter().enumerate() {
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

    /// A centre line of 400 m with the given curvature (the points don't
    /// matter for these tests).
    fn centre(k: Vec<f64>) -> Centre {
        let points: Vec<P> = (0..k.len()).map(|i| [i as f64, 0.0]).collect();
        let mut closed = points.clone();
        closed.push(points[0]);
        Centre { points, k, closed }
    }

    fn turn(id: &str, start: usize, apex: usize, end: usize) -> TurnDef {
        TurnDef {
            id: id.into(),
            name: String::new(),
            bend: Bend {
                left_hand: true,
                start,
                apex,
                end,
                min_radius_m: 50.0,
            },
            manual: false,
            sector: None,
            sector_manual: false,
        }
    }

    #[test]
    fn extent_follows_the_bend() {
        // a left-hander from 90 to 110 m
        let k: Vec<f64> = (0..400)
            .map(|i| if (90..=110).contains(&i) { 0.02 } else { 0.0 })
            .collect();
        let c = centre(k);
        assert_eq!(c.extent(100, None, None), (90, 110));
        // not past the next turn's apex
        assert_eq!(c.extent(100, None, Some(105)), (90, 104));
        // on a straight: 15 m each way
        assert_eq!(c.extent(300, None, None), (285, 315));
    }

    #[test]
    fn overlapping_turns_share_at_the_straightest_point() {
        // two apexes at 50 and 70 m, straightest in between at 62 m
        let k: Vec<f64> = (0..400)
            .map(|i| match i {
                62 => 0.001,
                40..=90 => 0.02,
                _ => 0.0,
            })
            .collect();
        let c = centre(k);
        let mut t = vec![turn("a", 40, 50, 80), turn("b", 45, 70, 90)];
        share_overlaps(&mut t, &c);
        assert_eq!((t[0].bend.start, t[0].bend.end), (40, 61));
        assert_eq!((t[1].bend.start, t[1].bend.end), (62, 90));
    }

    #[test]
    fn sector_starts_keep_the_ones_set_by_hand() {
        let mut a = turn("a", 90, 100, 110);
        a.sector = Some(60);
        a.sector_manual = true;
        let mut b = turn("b", 290, 300, 310);
        b.sector = Some(250);
        let t = vec![a, b];
        // braking 40 m before a, 80 m before b
        let earliest = [Some(40), Some(80)];
        let s = sector_starts(&t, &earliest, 400, true);
        assert_eq!(s[0], (60, 40)); // set by hand
        assert_eq!(s[1], (210, 90)); // 80 m + 10 m before the apex
        // without recomputing, a stored one is kept
        assert_eq!(sector_starts(&t, &earliest, 400, false)[1], (250, 50));
    }

    #[test]
    fn distance_ahead_wraps() {
        assert_eq!(ahead(90, 10, 100), 20);
        assert_eq!(ahead(10, 90, 100), 80);
    }
}
