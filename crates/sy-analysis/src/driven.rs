// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The area a driver used of a track, from their own laps: for tracks
//! without edge lines in the track data. It isn't the track's width: nobody
//! drives on the unused side of a straight, and valid laps cross the white
//! line on curbs.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use sy_model::api::DrivenArea;
use sy_model::channel::names;
use sy_model::{BlobHash, ChannelData, GameId, LapTelemetry};

/// Fewest laps with positions that make an area.
pub const DRIVEN_AREA_MIN_LAPS: usize = 5;
/// Most laps used for an area (callers pass the newest).
pub const DRIVEN_AREA_MAX_LAPS: usize = 50;

/// Car's center to the outer edge of its tires, metres. The games don't
/// report it; GT and formula cars are about 2 m wide.
const HALF_WIDTH_M: f64 = 1.0;
/// Distance between the area's points along the lap.
const SPACING_M: f64 = 2.0;
/// The direction of travel is taken over this many points before and after.
const DIRECTION_POINTS: usize = 5;
/// Laps further than this from the reference line are another part of the
/// track. Also the size of the search grid's cells.
const MAX_OFFSET_M: f64 = 20.0;
/// A lap further than this from the middle of the laps has left the track
/// (tracks are up to about 15 m wide, and the middle may be near one side).
const MAX_FROM_MIDDLE_M: f64 = 15.0;
/// The start's direction is taken over at least this distance.
const MIN_DIRECTION_M: f64 = 2.0;
/// The middle of the laps is averaged over this many points before and after.
const SMOOTHING_POINTS: usize = 5;
/// Longer steps between two samples are gaps in the data.
const MAX_GAP_M: f64 = 50.0;
/// A lap's segment must point roughly where the reference goes (cosine).
const MIN_ALIGNMENT: f64 = 0.7;
/// Laps read at once (limits the memory for their files).
const LAPS_AT_ONCE: usize = 8;
/// Entries before the cache starts over (about 100 kB each).
const CACHE_MAX: usize = 64;

type P = [f64; 2];
/// Areas by the laps they were made of (a lap's file never changes), so
/// new and deleted laps lead to a new area.
type Cache = Mutex<HashMap<Vec<BlobHash>, Option<Arc<DrivenArea>>>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Cache::default)
}

/// True if the game's laps can be laid over each other. iRacing's live
/// telemetry has no position, and the calculated one drifts.
pub fn has_driven_area(track_key: &str) -> bool {
    track_key.split(':').next() != Some(GameId::Iracing.as_str())
}

/// The area driven in the laps with the given telemetry files (one track,
/// newest first), read with `load`. None with fewer than
/// [`DRIVEN_AREA_MIN_LAPS`] usable laps. Results are cached, unless a lap
/// couldn't be read.
pub fn driven_area<E: std::fmt::Display>(
    hashes: &[BlobHash],
    mut load: impl FnMut(&BlobHash) -> Result<Vec<u8>, E>,
) -> Option<Arc<DrivenArea>> {
    // the same file twice (a lap imported again) is one lap
    let mut seen = HashSet::new();
    let hashes: Vec<BlobHash> = hashes
        .iter()
        .filter(|h| seen.insert(*h))
        .take(DRIVEN_AREA_MAX_LAPS)
        .cloned()
        .collect();
    if hashes.len() < DRIVEN_AREA_MIN_LAPS {
        return None;
    }
    if let Some(area) = cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&hashes)
    {
        return area.clone();
    }
    let mut complete = true;
    let mut lines = Vec::new();
    for part in hashes.chunks(LAPS_AT_ONCE) {
        let files: Vec<Vec<u8>> = part.iter().filter_map(|h| load(h).ok()).collect();
        complete &= files.len() == part.len();
        for line in parallel(&files, |f| positions(f)) {
            match line {
                Ok(l) => lines.extend(l),
                Err(()) => complete = false,
            }
        }
    }
    let area = area(&lines).map(Arc::new);
    if complete {
        let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= CACHE_MAX {
            cache.clear();
        }
        cache.insert(hashes, area.clone());
    }
    area
}

/// `f` of every item, on all processors, in order.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = items.len().div_ceil(threads).max(1);
    let f = &f;
    std::thread::scope(|s| {
        let workers: Vec<_> = items
            .chunks(chunk)
            .map(|part| s.spawn(move || part.iter().map(f).collect::<Vec<R>>()))
            .collect();
        workers
            .into_iter()
            .flat_map(|w| match w.join() {
                Ok(r) => r,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    })
}

/// A lap's line; Ok(None) if it has no positions, Err if the file is bad.
fn positions(file: &[u8]) -> Result<Option<Vec<P>>, ()> {
    let t = LapTelemetry::from_parquet_channels(file.to_vec(), |n| {
        n == names::POS_X || n == names::POS_Y
    })
    .map_err(|_| ())?;
    let values = |name| match &t.channel(name)?.data {
        ChannelData::F32(v) => Some(v.iter().map(|&v| f64::from(v)).collect::<Vec<_>>()),
        ChannelData::F64(v) => Some(v.clone()),
        _ => None,
    };
    let (Some(x), Some(y)) = (values(names::POS_X), values(names::POS_Y)) else {
        return Ok(None);
    };
    let line: Vec<P> = x
        .into_iter()
        .zip(y)
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .map(|(x, y)| [x, y])
        .collect();
    Ok((line.len() > 1).then_some(line))
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn length(a: P) -> f64 {
    a[0].hypot(a[1])
}

/// The line as a loop (its first point again at the end) if the lap ends
/// where it began, without the part driven twice, or else as it is.
fn closed(line: &[P]) -> Vec<P> {
    let mut line = line.to_vec();
    let (Some(&first), Some(&last)) = (line.first(), line.last()) else {
        return line;
    };
    if length(sub(first, last)) >= MAX_GAP_M {
        return line;
    }
    let Some(&next) = line
        .iter()
        .find(|p| length(sub(**p, first)) >= MIN_DIRECTION_M)
    else {
        return line;
    };
    let ahead = sub(next, first);
    // samples past the start of the lap
    while line.len() > 2
        && line.last().is_some_and(|&p| {
            let d = sub(p, first);
            length(d) < MAX_GAP_M && dot(d, ahead) >= 0.0
        })
    {
        line.pop();
    }
    line.push(first);
    line
}

/// Points [`SPACING_M`] apart along the line.
fn evenly_spaced(line: &[P]) -> Vec<P> {
    let mut out = vec![line[0]];
    let mut need = SPACING_M;
    for w in line.windows(2) {
        let d = sub(w[1], w[0]);
        let len = length(d);
        let mut at = 0.0;
        while len - at >= need {
            at += need;
            out.push([w[0][0] + d[0] * at / len, w[0][1] + d[1] * at / len]);
            need = SPACING_M;
        }
        need -= len - at;
    }
    out
}

/// Where the area is measured: a point of the reference line and the
/// direction of travel there.
struct Station {
    at: P,
    dir: P,
}

impl Station {
    /// The point `offset` metres left of the station.
    fn beside(&self, offset: f64) -> P {
        [
            self.at[0] - self.dir[1] * offset,
            self.at[1] + self.dir[0] * offset,
        ]
    }
}

/// The index `by` points further; around the start line in a loop.
fn step(i: usize, by: isize, n: usize, looped: bool) -> usize {
    let to = i as isize + by;
    if looped {
        to.rem_euclid(n as isize) as usize
    } else {
        to.clamp(0, n as isize - 1) as usize
    }
}

/// The stations along a line, and whether it's a loop.
fn stations(reference: &[P]) -> (Vec<Station>, bool) {
    let line = closed(reference);
    let looped = line.len() > 2 && line.first() == line.last();
    let mut p = evenly_spaced(&line);
    // the start again
    if looped && p.len() > 2 && length(sub(p[p.len() - 1], p[0])) < SPACING_M / 2.0 {
        p.pop();
    }
    let n = p.len();
    let reach = DIRECTION_POINTS as isize;
    let stations = (0..n)
        .filter_map(|i| {
            let d = sub(p[step(i, reach, n, looped)], p[step(i, -reach, n, looped)]);
            let len = length(d);
            (len > 0.0).then(|| Station {
                at: p[i],
                dir: [d[0] / len, d[1] / len],
            })
        })
        .collect();
    (stations, looped)
}

/// The line in the middle of the laps (their median at each station),
/// smoothed.
fn middle(stations: &[Station], looped: bool, offsets: &[Vec<Option<f64>>]) -> Vec<P> {
    let n = stations.len();
    let medians: Vec<f64> = (0..n)
        .map(|i| {
            let mut o: Vec<f64> = offsets.iter().filter_map(|o| o[i]).collect();
            o.sort_by(f64::total_cmp);
            o.get(o.len() / 2).copied().unwrap_or(0.0)
        })
        .collect();
    let reach = SMOOTHING_POINTS as isize;
    let mut line: Vec<P> = (0..n)
        .map(|i| {
            let sum: f64 = (-reach..=reach)
                .map(|by| medians[step(i, by, n, looped)])
                .sum();
            stations[i].beside(sum / (2 * reach + 1) as f64)
        })
        .collect();
    if looped {
        line.extend(line.first().copied());
    }
    line
}

/// How far left of each station the lap passes (negative: right of it);
/// None where it doesn't.
fn offsets(stations: &[Station], lap: &[P]) -> Vec<Option<f64>> {
    let cell = |v: f64| (v / MAX_OFFSET_M).floor() as i64;
    let lap = closed(lap);
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, w) in lap.windows(2).enumerate() {
        let len = length(sub(w[1], w[0]));
        if len == 0.0 || len > MAX_GAP_M {
            continue;
        }
        for x in cell(w[0][0].min(w[1][0]))..=cell(w[0][0].max(w[1][0])) {
            for y in cell(w[0][1].min(w[1][1]))..=cell(w[0][1].max(w[1][1])) {
                grid.entry((x, y)).or_default().push(i);
            }
        }
    }
    stations
        .iter()
        .map(|s| {
            let left = [-s.dir[1], s.dir[0]];
            let (cx, cy) = (cell(s.at[0]), cell(s.at[1]));
            let mut best: Option<f64> = None;
            for i in (cx - 1..=cx + 1)
                .flat_map(|x| (cy - 1..=cy + 1).map(move |y| (x, y)))
                .filter_map(|c| grid.get(&c))
                .flatten()
            {
                let (a, b) = (sub(lap[*i], s.at), sub(lap[i + 1], s.at));
                let (from, to) = (dot(a, s.dir), dot(b, s.dir));
                // the segment that crosses the line across the track here
                if from > 0.0 || to <= 0.0 || to - from < MIN_ALIGNMENT * length(sub(b, a)) {
                    continue;
                }
                let f = -from / (to - from);
                let offset = dot(a, left) * (1.0 - f) + dot(b, left) * f;
                if offset.abs() <= MAX_OFFSET_M && best.is_none_or(|b| offset.abs() < b.abs()) {
                    best = Some(offset);
                }
            }
            best
        })
        .collect()
}

/// Leaves out where a lap left the track: the whole stretch between passing
/// the middle before and after it. There the other laps are further out, so
/// the border has no step.
fn drop_excursions(offsets: &mut [Option<f64>]) {
    let crosses = |a: Option<f64>, b: Option<f64>| matches!((a, b), (Some(a), Some(b)) if (a > 0.0) != (b > 0.0));
    let mut from = 0;
    for to in 1..=offsets.len() {
        if to < offsets.len() && !crosses(offsets[to - 1], offsets[to]) {
            continue;
        }
        let stretch = &mut offsets[from..to];
        if stretch
            .iter()
            .any(|o| o.is_some_and(|o| o.abs() > MAX_FROM_MIDDLE_M))
        {
            stretch.fill(None);
        }
        from = to;
    }
}

/// The area the lines cover, measured from the middle of all laps: from a
/// single lap that ran wide in a hairpin, the lines across the track would
/// meet on the inside.
fn area(lines: &[Vec<P>]) -> Option<DrivenArea> {
    if lines.len() < DRIVEN_AREA_MIN_LAPS {
        return None;
    }
    let (first, looped) = stations(&lines[0]);
    let from_first = parallel(lines, |l| offsets(&first, l));
    let (stations, _) = stations(&middle(&first, looped, &from_first));
    let offsets = parallel(lines, |l| {
        let mut o = offsets(&stations, l);
        drop_excursions(&mut o);
        o
    });
    // centimetres are plenty and keep the answer small
    let point = |p: P| p.map(|v| ((v * 100.0).round() / 100.0) as f32);
    let mut out = DrivenArea {
        laps: u32::try_from(lines.len()).unwrap_or(u32::MAX),
        left: Vec::with_capacity(stations.len()),
        right: Vec::with_capacity(stations.len()),
    };
    for (i, s) in stations.iter().enumerate() {
        let here = || offsets.iter().filter_map(|o| o[i]);
        let (Some(min), Some(max)) = (here().reduce(f64::min), here().reduce(f64::max)) else {
            continue;
        };
        out.left.push(point(s.beside(max + HALF_WIDTH_M)));
        out.right.push(point(s.beside(min - HALF_WIDTH_M)));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sy_model::{Channel, Unit};

    /// A counter-clockwise lap on a circle around the origin.
    fn circle(radius: f64) -> Vec<P> {
        (0..400)
            .map(|i| {
                let a = f64::from(i) / 400.0 * std::f64::consts::TAU;
                [radius * a.cos(), radius * a.sin()]
            })
            .collect()
    }

    fn file(line: &[P]) -> Vec<u8> {
        let channel = |name, k: usize| {
            let v = line.iter().map(|p| p[k] as f32).collect();
            Channel::new(name, Unit::Meter, ChannelData::F32(v))
        };
        LapTelemetry::new(10.0)
            .with_channel(channel(names::POS_X, 0))
            .unwrap()
            .with_channel(channel(names::POS_Y, 1))
            .unwrap()
            .to_parquet()
            .unwrap()
    }

    fn radius(p: [f32; 2]) -> f32 {
        p[0].hypot(p[1])
    }

    #[test]
    fn covers_all_laps_and_the_car() {
        let laps: Vec<_> = [200.0, 203.0, 198.0, 201.0, 199.0].map(circle).to_vec();
        let a = area(&laps).unwrap();
        assert_eq!(a.laps, 5);
        assert_eq!(a.left.len(), a.right.len());
        assert!(a.left.len() > 600, "all the way around");
        // counter-clockwise: left is inside; also at the start line
        for (l, r) in a.left.iter().zip(&a.right) {
            assert!((radius(*l) - 197.0).abs() < 0.2, "left {}", radius(*l));
            assert!((radius(*r) - 204.0).abs() < 0.2, "right {}", radius(*r));
        }
    }

    #[test]
    fn a_wide_first_lap_does_not_cut_the_hairpin() {
        // there, around a half circle and back; the first lap 14 m wider
        let lap = |r: f64| {
            let mut l: Vec<P> = (-100..200).map(|i| [f64::from(i), -r]).collect();
            l.extend((0..60).map(|i| {
                let a = f64::from(i) / 60.0 * std::f64::consts::PI;
                [200.0 + r * a.sin(), -r * a.cos()]
            }));
            l.extend((0..200).map(|i| [200.0 - f64::from(i), r]));
            l
        };
        let a = area(&[24.0, 10.0, 11.0, 10.5, 12.0].map(lap)).unwrap();
        for side in [&a.left, &a.right] {
            for w in side.windows(2) {
                let d = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
                assert!(d < 6.0, "{:?} to {:?}", w[0], w[1]);
            }
        }
    }

    #[test]
    fn a_lap_off_the_track_does_not_count_there() {
        // straight on along x, crossing from side to side
        let lap = |phase: f64, off: f64| -> Vec<P> {
            (0..500)
                .map(|i| {
                    let x = f64::from(i);
                    // 200 to 300 m: up to `off` metres to the left
                    let away = ((x - 200.0) / 100.0 * std::f64::consts::PI).sin();
                    let away = if (200.0..300.0).contains(&x) {
                        away * off
                    } else {
                        0.0
                    };
                    [x, 2.0 * (x / 20.0 + phase).sin() + away]
                })
                .collect()
        };
        for off in [18.0, 40.0] {
            let a = area(&[
                lap(0.0, 0.0),
                lap(1.0, 0.0),
                lap(2.0, off),
                lap(3.0, 0.0),
                lap(4.0, 0.0),
                lap(5.0, 0.0),
            ])
            .unwrap();
            for l in &a.left {
                assert!(l[1] < 3.5, "{off}: {l:?}");
            }
        }
    }

    #[test]
    fn an_overlap_at_the_line_leaves_no_kink() {
        let mut laps: Vec<_> = [200.0, 203.0, 198.0, 201.0, 199.0].map(circle).to_vec();
        for lap in &mut laps {
            // 10 m past the start
            let again: Vec<P> = lap[..4].to_vec();
            lap.extend(again);
        }
        let a = area(&laps).unwrap();
        for (l, r) in a.left.iter().zip(&a.right) {
            assert!((radius(*l) - 197.0).abs() < 0.2, "left {}", radius(*l));
            assert!((radius(*r) - 204.0).abs() < 0.2, "right {}", radius(*r));
        }
    }

    #[test]
    fn ignores_other_parts_of_the_track() {
        // the way back runs 10 m beside the way there
        let there = |y: f64| {
            let mut l: Vec<P> = (0..=100).map(|i| [f64::from(i) * 5.0, y]).collect();
            l.extend((0..=100).map(|i| [500.0 - f64::from(i) * 5.0, 10.0 + y]));
            l
        };
        let a = area(&[0.0, 0.5, 1.0, -0.5, 0.0].map(there)).unwrap();
        // halfway along the way there
        assert!((a.left[125][1] - 2.0).abs() < 0.05, "{:?}", a.left[125]);
        assert!((a.right[125][1] + 1.5).abs() < 0.05, "{:?}", a.right[125]);
    }

    #[test]
    fn needs_enough_laps_and_caches() {
        let files: Vec<Vec<u8>> = (0..5)
            .map(|i| file(&circle(300.0 + f64::from(i))))
            .collect();
        let hashes: Vec<BlobHash> = files.iter().map(|f| BlobHash::of(f)).collect();
        let reads = std::cell::Cell::new(0);
        let load = |h: &BlobHash| {
            reads.set(reads.get() + 1);
            let i = hashes.iter().position(|x| x == h).unwrap();
            Ok::<_, String>(files[i].clone())
        };
        assert!(driven_area(&hashes[..4], load).is_none());
        let twice = [&hashes[..4], &hashes[..1]].concat();
        assert!(driven_area(&twice, load).is_none(), "one lap twice");
        assert_eq!(reads.get(), 0);

        // a lap that can't be read isn't remembered
        assert!(driven_area(&hashes, |_| Err::<Vec<u8>, _>("gone")).is_none());
        assert_eq!(driven_area(&hashes, load).unwrap().laps, 5);
        assert_eq!(reads.get(), 5);
        assert!(driven_area(&hashes, load).is_some());
        assert_eq!(reads.get(), 5, "cached");
    }

    #[test]
    fn laps_without_positions_do_not_count() {
        let mut files: Vec<Vec<u8>> = (0..4)
            .map(|i| file(&circle(400.0 + f64::from(i))))
            .collect();
        files.push(file(&[[f64::NAN, f64::NAN]; 10]));
        let hashes: Vec<BlobHash> = files.iter().map(|f| BlobHash::of(f)).collect();
        let area = driven_area(&hashes, |h| {
            let i = hashes.iter().position(|x| x == h).unwrap();
            Ok::<_, String>(files[i].clone())
        });
        assert!(area.is_none());
    }

    #[test]
    fn not_for_iracing() {
        assert!(!has_driven_area("iracing:439:Full Course"));
        assert!(has_driven_area("lmu:fuji_speedway:4536"));
        assert!(has_driven_area("f1_25:11"));
    }
}
