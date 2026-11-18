// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Builds a track's edge lines from two driven laps: one with the left
//! tyres on the left white line, one with the right tyres on the right line.
//! `align` moves existing edges into another game's coordinates using one
//! such lap there. See `README.md` next to this crate for the process.

mod align;
mod geom;
mod lmu;
mod svg;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};
use sy_capture::pipeline::{SpoolChain, decoder_for, recorder_config};
use sy_capture::{RawSource, Recorder, RecorderOutput};
use sy_model::channel::names;
use sy_model::{ChannelData, GameId, LapFlags};

use geom::{Index, P, dist, dot, left_normal, length, percentile, resample, sub, tangents};

const USAGE: &str = "\
usage:
  track-edges laps  <file.syraw>...
  track-edges build <file.syraw>... --left <lap> --right <lap> --half-width <m>
                    [--out <edges.json>] [--svg <check.svg>] [--spacing <m>]
  track-edges align <reference.json> <file.syraw>... [--left <lap>] [--right <lap>]
                    --half-width <m> [--out <edges.json>] [--svg <check.svg>]

<lap> is the number in the first column of `track-edges laps`.
--half-width: distance from the car's centre to the outer edge of its tyres.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("laps") => load(files_of(&args[1..])).map(|r| list(&r)),
        Some("build") => build(&args[1..]),
        Some("align") => align_cmd(&args[1..]),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

struct SessionInfo {
    game: GameId,
    track_key: String,
    track_name: String,
    car_name: String,
}

struct LapInfo {
    session: usize,
    number: u32,
    flags: LapFlags,
    time_s: f64,
    /// Positions in the map plane, with the speed (m/s) at each
    pos: Vec<P>,
    speed: Vec<f64>,
}

struct Recording {
    files: Vec<PathBuf>,
    sessions: Vec<SessionInfo>,
    laps: Vec<LapInfo>,
    /// LMU only
    game_edges: Vec<lmu::GameEdge>,
}

fn files_of(args: &[String]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i].starts_with("--") {
            i += 2;
        } else {
            files.push(PathBuf::from(&args[i]));
            i += 1;
        }
    }
    files
}

fn values(data: &ChannelData) -> Vec<f64> {
    match data {
        ChannelData::F32(v) => v.iter().map(|&x| f64::from(x)).collect(),
        ChannelData::F64(v) => v.clone(),
        ChannelData::I32(v) => v.iter().map(|&x| f64::from(x)).collect(),
        ChannelData::Bool(v) => v.iter().map(|&x| f64::from(u8::from(x))).collect(),
    }
}

/// Replays the raw recordings through the app's decoder and lap recorder.
fn load(files: Vec<PathBuf>) -> Result<Recording, String> {
    if files.is_empty() {
        return Err(USAGE.to_string());
    }
    let mut source = SpoolChain::open(&files).map_err(|e| format!("open: {e}"))?;
    let game = source.game();
    let mut decoder = decoder_for(game).ok_or("no decoder for this game")?;
    let mut recorder = Recorder::new(recorder_config(game));
    let mut lmu = (game == GameId::Lmu).then(lmu::Collector::default);

    let mut out = Vec::new();
    let mut lap_count = 0;
    let mut handle = |out: &mut Vec<RecorderOutput>, o: Vec<RecorderOutput>| {
        lap_count += o
            .iter()
            .filter(|o| matches!(o, RecorderOutput::Lap(_)))
            .count();
        out.extend(o);
        lap_count
    };
    let mut done = 0;
    while let Some(rec) = source
        .next_record(Duration::ZERO)
        .map_err(|e| format!("read: {e}"))?
    {
        if let Some(c) = lmu.as_mut() {
            c.feed(&rec, done);
        }
        for event in decoder.decode(&rec).map_err(|e| format!("decode: {e}"))? {
            done = handle(&mut out, recorder.handle(event));
        }
    }
    for event in decoder.finish() {
        handle(&mut out, recorder.handle(event));
    }
    handle(&mut out, recorder.finish());

    let mut sessions = Vec::new();
    let mut session_index = HashMap::new();
    let mut laps = Vec::new();
    for o in out {
        match o {
            RecorderOutput::SessionStarted(s)
            | RecorderOutput::SessionUpdated(s)
            | RecorderOutput::SessionEnded(s) => {
                let info = SessionInfo {
                    game: s.game,
                    track_key: s.track_key.clone(),
                    track_name: s.track_name.clone(),
                    car_name: s.car_name.clone(),
                };
                match session_index.get(&s.id) {
                    Some(&i) => sessions[i] = info,
                    None => {
                        session_index.insert(s.id, sessions.len());
                        sessions.push(info);
                    }
                }
            }
            RecorderOutput::Lap(l) => {
                let tel = &l.telemetry;
                let ch = |n: &str| tel.channel(n).map(|c| values(&c.data)).unwrap_or_default();
                let (x, y, v, t) = (
                    ch(names::POS_X),
                    ch(names::POS_Y),
                    ch(names::SPEED),
                    ch(names::TIME),
                );
                let mut pos = Vec::new();
                let mut speed = Vec::new();
                for i in 0..x.len().min(y.len()) {
                    if x[i].is_finite() && y[i].is_finite() {
                        pos.push([x[i], y[i]]);
                        speed.push(v.get(i).copied().unwrap_or(f64::NAN));
                    }
                }
                let time_s = l.lap.lap_time_ms.map_or_else(
                    || t.last().copied().unwrap_or(0.0) - t.first().copied().unwrap_or(0.0),
                    |ms| f64::from(ms) / 1000.0,
                );
                laps.push(LapInfo {
                    session: *session_index.get(&l.lap.session_id).unwrap_or(&0),
                    number: l.lap.number,
                    flags: l.lap.flags,
                    time_s,
                    pos,
                    speed,
                });
            }
        }
    }
    Ok(Recording {
        files,
        sessions,
        laps,
        game_edges: lmu.map(|c| c.edges).unwrap_or_default(),
    })
}

fn flags(f: &LapFlags) -> String {
    let mut s = Vec::new();
    if f.out_lap {
        s.push("out");
    }
    if f.in_lap {
        s.push("in");
    }
    if f.incomplete {
        s.push("incomplete");
    }
    if f.flashback {
        s.push("flashback");
    }
    s.join(",")
}

fn list(r: &Recording) {
    for (i, s) in r.sessions.iter().enumerate() {
        println!(
            "session {i}: {} · {} ({}) · {}",
            s.game.display_name(),
            s.track_name,
            s.track_key,
            s.car_name
        );
    }
    println!();
    println!("  lap  session  game lap  time      driven    avg speed  flags");
    for (i, l) in r.laps.iter().enumerate() {
        let avg =
            l.speed.iter().filter(|v| v.is_finite()).sum::<f64>() / l.speed.len().max(1) as f64;
        println!(
            "  {i:>3}  {:>7}  {:>8}  {:>6.1} s  {:>6.0} m  {:>5.0} km/h  {}",
            l.session,
            l.number,
            l.time_s,
            length(&l.pos),
            avg * 3.6,
            flags(&l.flags)
        );
    }
}

fn arg<T: std::str::FromStr>(args: &[String], name: &str) -> Result<Option<T>, String> {
    match args.iter().position(|a| a == name) {
        None => Ok(None),
        Some(i) => args
            .get(i + 1)
            .and_then(|v| v.parse().ok())
            .map(Some)
            .ok_or_else(|| format!("{name}: missing or invalid value\n\n{USAGE}")),
    }
}

/// Edge line from a lap driven with the tyres on the line: the car's path
/// moved sideways by the half width (to the left for the left edge).
fn edge_from(lap: &LapInfo, side: f64, half_width: f64, spacing: f64) -> Vec<P> {
    let moving: Vec<P> = lap
        .pos
        .iter()
        .zip(&lap.speed)
        .filter(|(_, v)| !v.is_finite() || **v > 1.0)
        .map(|(p, _)| *p)
        .collect();
    // fine, even spacing first so the direction is taken over ~1.5 m
    let fine = resample(&moving, 0.25);
    let dir = tangents(&fine, 6);
    let shifted: Vec<P> = fine
        .iter()
        .zip(&dir)
        .map(|(p, t)| {
            let n = left_normal(*t);
            [
                p[0] + side * half_width * n[0],
                p[1] + side * half_width * n[1],
            ]
        })
        .collect();
    resample(&shifted, spacing)
}

fn stats(v: &[f64]) -> String {
    format!(
        "median {:.2} m, 10–90 % {:.2} … {:.2} m",
        percentile(v, 50.0),
        percentile(v, 10.0),
        percentile(v, 90.0)
    )
}

fn required<T: std::str::FromStr>(args: &[String], name: &str) -> Result<T, String> {
    arg(args, name)?.ok_or(format!("{name} is missing\n\n{USAGE}"))
}

fn lap(r: &Recording, i: usize) -> Result<&LapInfo, String> {
    r.laps
        .get(i)
        .ok_or(format!("there is no lap {i}; see `track-edges laps`"))
}

/// Fails if the left lap doesn't run left of the right lap.
fn check_sides(ll: &LapInfo, rl: &LapInfo, left_i: usize, right_i: usize) -> Result<(), String> {
    let rpath = resample(&rl.pos, 1.0);
    let ridx = Index::new(&rpath);
    let side: Vec<f64> = resample(&ll.pos, 5.0)
        .iter()
        .filter_map(|&p| {
            let n = ridx.nearest(p, 40.0)?;
            Some(dot(sub(p, n.point), left_normal(ridx.direction(n.seg))))
        })
        .collect();
    if percentile(&side, 50.0) < 0.0 {
        return Err(format!(
            "lap {left_i} runs to the right of lap {right_i}: swap --left and --right"
        ));
    }
    Ok(())
}

fn header(session: &SessionInfo) -> String {
    format!(
        "{} · {} · {}",
        session.game.display_name(),
        session.track_name,
        session.car_name
    )
}

/// Checks of a finished pair of edges against the recording: track width,
/// the game's own edge (LMU) and where the other laps' tyres were.
fn checks(
    r: &Recording,
    track_key: &str,
    edge_laps: &[(&str, usize)],
    half: f64,
    left: &[P],
    right: &[P],
) -> Vec<String> {
    let mut report = Vec::new();
    let (li, ri) = (Index::new(left), Index::new(right));
    let width: Vec<f64> = left
        .iter()
        .filter_map(|&p| ri.nearest(p, 60.0).map(|n| n.dist))
        .collect();
    report.push(format!("track width: {}", stats(&width)));

    // the game's own edge (LMU)
    if !r.game_edges.is_empty() {
        for &(name, i) in edge_laps {
            let g: Vec<f64> = r
                .game_edges
                .iter()
                .filter(|e| e.lap == i)
                .map(|e| e.gap)
                .collect();
            report.push(format!(
                "game: {name} lap, car centre to the game's edge: {} (the half width is {half:.2} m; \
                 a narrow spread means the tyres stayed on the line)",
                stats(&g)
            ));
        }
        let d: Vec<f64> = r
            .game_edges
            .iter()
            .filter_map(|e| {
                let a = li.nearest(e.point, 5.0).map(|n| n.dist);
                let b = ri.nearest(e.point, 5.0).map(|n| n.dist);
                match (a, b) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                }
            })
            .collect();
        let over = d.iter().filter(|&&d| d > 0.5).count() as f64 / d.len().max(1) as f64;
        report.push(format!(
            "game: its edge points (all laps) to the edges: {}, {:.0} % over 0.5 m ({} points)",
            stats(&d),
            over * 100.0,
            d.len()
        ));
    }

    // other laps on this track: where were their tyres?
    let mut beyond = Vec::new();
    for l in other_laps(r, track_key, edge_laps) {
        for (p, v) in l.pos.iter().zip(&l.speed) {
            if v.is_finite() && *v < 10.0 {
                continue;
            }
            let (Some(a), Some(b)) = (li.nearest(*p, 60.0), ri.nearest(*p, 60.0)) else {
                continue;
            };
            let w = dist(a.point, b.point);
            // outside if further from the other edge than the edges are apart
            let s = if b.dist > w && a.dist < b.dist {
                a.dist
            } else if a.dist > w && b.dist < a.dist {
                b.dist
            } else {
                -a.dist.min(b.dist)
            };
            beyond.push(s + half);
        }
    }
    if !beyond.is_empty() {
        let share =
            |m: f64| beyond.iter().filter(|&&b| b > m).count() as f64 / beyond.len() as f64 * 100.0;
        report.push(format!(
            "other laps: outer tyre more than 0.3 m beyond a line in {:.1} % of samples, more than 2 m in {:.1} % \
             (kerbs and off-track moments)",
            share(0.3),
            share(2.0)
        ));
    }
    report
}

/// Laps of the track other than the edge laps, without out- and in-laps.
fn other_laps<'a>(
    r: &'a Recording,
    track_key: &'a str,
    edge_laps: &'a [(&str, usize)],
) -> impl Iterator<Item = &'a LapInfo> {
    r.laps.iter().enumerate().filter_map(move |(i, l)| {
        (!edge_laps.iter().any(|e| e.1 == i)
            && !l.flags.out_lap
            && !l.flags.in_lap
            && r.sessions[l.session].track_key == track_key)
            .then_some(l)
    })
}

fn round(p: &[P]) -> Vec<[f64; 2]> {
    p.iter()
        .map(|q| {
            [
                (q[0] * 100.0).round() / 100.0,
                (q[1] * 100.0).round() / 100.0,
            ]
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn write_outputs(
    args: &[String],
    r: &Recording,
    session: &SessionInfo,
    edge_laps: &[(&str, usize)],
    spacing: f64,
    source: Value,
    left: &[P],
    right: &[P],
    report: &[String],
) -> Result<(), String> {
    if let Some(path) = arg::<PathBuf>(args, "--out")? {
        let doc = json!({
            "format": 1,
            "game": session.game.as_str(),
            "track_key": session.track_key,
            "track_name": session.track_name,
            "plane": "pos_x/pos_y, metres",
            "spacing_m": spacing,
            "source": source,
            "left": round(left),
            "right": round(right),
        });
        std::fs::write(
            &path,
            serde_json::to_string(&doc).map_err(|e| e.to_string())? + "\n",
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    if let Some(path) = arg::<PathBuf>(args, "--svg")? {
        let laps: Vec<&[P]> = other_laps(r, &session.track_key, edge_laps)
            .map(|l| l.pos.as_slice())
            .collect();
        let game: Vec<P> = r.game_edges.iter().map(|e| e.point).collect();
        std::fs::write(&path, svg::render(left, right, &laps, &game, report))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    Ok(())
}

fn file_names(r: &Recording) -> Vec<String> {
    r.files
        .iter()
        .filter_map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect()
}

fn lap_ref(l: &LapInfo) -> Value {
    json!({ "session": l.session, "lap": l.number })
}

fn build(args: &[String]) -> Result<(), String> {
    let left_i: usize = required(args, "--left")?;
    let right_i: usize = required(args, "--right")?;
    let half: f64 = required(args, "--half-width")?;
    let spacing: f64 = arg(args, "--spacing")?.unwrap_or(1.0);
    let r = load(files_of(args))?;
    let (ll, rl) = (lap(&r, left_i)?, lap(&r, right_i)?);
    let session = &r.sessions[ll.session];
    if r.sessions[rl.session].track_key != session.track_key {
        return Err("the two laps are on different tracks".into());
    }
    check_sides(ll, rl, left_i, right_i)?;

    let left = edge_from(ll, 1.0, half, spacing);
    let right = edge_from(rl, -1.0, half, spacing);

    let mut report = vec![header(session)];
    report.push(format!(
        "edges: left {:.0} m, right {:.0} m ({} + {} points, {spacing} m apart)",
        length(&left),
        length(&right),
        left.len(),
        right.len()
    ));
    let gap = |e: &[P]| e.first().zip(e.last()).map_or(0.0, |(a, b)| dist(*a, *b));
    report.push(format!(
        "open ends at the line: left {:.1} m, right {:.1} m (more than a few metres: the lap stopped short of the line)",
        gap(&left),
        gap(&right)
    ));
    let edge_laps = [("left", left_i), ("right", right_i)];
    report.extend(checks(
        &r,
        &session.track_key,
        &edge_laps,
        half,
        &left,
        &right,
    ));
    for line in &report {
        println!("{line}");
    }
    let source = json!({
        "method": "driven, tyres on the white line",
        "car": session.car_name,
        "half_width_m": half,
        "files": file_names(&r),
        "left_lap": lap_ref(ll),
        "right_lap": lap_ref(rl),
    });
    write_outputs(
        args, &r, session, &edge_laps, spacing, source, &left, &right, &report,
    )
}

/// Reads an edge file written by `build` (or `align`).
fn read_edges(path: &PathBuf) -> Result<(Value, Vec<P>, Vec<P>), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if doc["format"] != 1 {
        return Err(format!("{}: not an edge file of format 1", path.display()));
    }
    let line = |k: &str| -> Result<Vec<P>, String> {
        doc[k]
            .as_array()
            .ok_or(format!("{}: no {k} edge", path.display()))?
            .iter()
            .map(|p| match (p[0].as_f64(), p[1].as_f64()) {
                (Some(x), Some(y)) => Ok([x, y]),
                _ => Err(format!("{}: bad point in {k}", path.display())),
            })
            .collect()
    };
    let (l, r) = (line("left")?, line("right")?);
    Ok((doc, l, r))
}

/// Where along a driven edge it differs most from the reference: up to
/// three places at least 100 m apart, as (metres after the line, distance).
fn worst_places(d: &[(f64, f64)]) -> String {
    let mut sorted: Vec<&(f64, f64)> = d.iter().collect();
    sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut picked: Vec<&(f64, f64)> = Vec::new();
    for p in sorted {
        if picked.iter().all(|q| (q.0 - p.0).abs() > 100.0) {
            picked.push(p);
        }
        if picked.len() == 3 {
            break;
        }
    }
    picked
        .iter()
        .map(|p| format!("{:.2} m at {:.0} m", p.1, p.0))
        .collect::<Vec<_>>()
        .join(", ")
}

fn align_cmd(args: &[String]) -> Result<(), String> {
    let mut files = files_of(args);
    if files.len() < 2 {
        return Err(USAGE.to_string());
    }
    let ref_path = files.remove(0);
    let (reference, ref_left, ref_right) = read_edges(&ref_path)?;
    let left_i: Option<usize> = arg(args, "--left")?;
    let right_i: Option<usize> = arg(args, "--right")?;
    let half: f64 = required(args, "--half-width")?;
    if left_i.is_none() && right_i.is_none() {
        return Err(format!("give --left, --right or both\n\n{USAGE}"));
    }
    let r = load(files)?;
    let ll = left_i.map(|i| lap(&r, i)).transpose()?;
    let rl = right_i.map(|i| lap(&r, i)).transpose()?;
    let first = ll.or(rl).expect("one lap");
    let session = &r.sessions[first.session];
    if let (Some(a), Some(b)) = (ll, rl) {
        if r.sessions[b.session].track_key != session.track_key {
            return Err("the two laps are on different tracks".into());
        }
        check_sides(a, b, left_i.unwrap_or(0), right_i.unwrap_or(0))?;
    }

    // driven edges at 1 m, in this game's plane
    let driven_left = ll.map(|l| edge_from(l, 1.0, half, 1.0));
    let driven_right = rl.map(|l| edge_from(l, -1.0, half, 1.0));
    let mut named: Vec<(&str, align::Pair<'_>)> = Vec::new();
    if let Some(d) = &driven_left {
        named.push((
            "left",
            align::Pair {
                driven: d,
                reference: &ref_left,
            },
        ));
    }
    if let Some(d) = &driven_right {
        named.push((
            "right",
            align::Pair {
                driven: d,
                reference: &ref_right,
            },
        ));
    }
    let pairs: Vec<align::Pair<'_>> = named.iter().map(|n| n.1).collect();
    let to_ref = align::align(&pairs);

    // same driving direction?
    let mut along = Vec::new();
    for pair in &pairs {
        let ix = Index::new(pair.reference);
        let dir = tangents(pair.driven, 3);
        for (p, t) in pair.driven.iter().zip(&dir).step_by(10) {
            if let Some(n) = ix.nearest(to_ref.apply(*p), 40.0) {
                let rot = align::Rigid {
                    angle: to_ref.angle,
                    shift: [0.0, 0.0],
                }
                .apply(*t);
                along.push(dot(rot, ix.direction(n.seg)));
            }
        }
    }
    if percentile(&along, 50.0) < 0.0 {
        return Err("the reference runs the other way round".into());
    }

    let mut report = vec![header(session)];
    report.push(format!(
        "reference: {} · {} ({})",
        reference["game"].as_str().unwrap_or("?"),
        reference["track_name"].as_str().unwrap_or("?"),
        ref_path
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().into_owned())
    ));
    let to_this = to_ref.inverse();
    report.push(format!(
        "fit: reference turned by {:.3}° and moved by {:.1} / {:.1} m",
        to_this.angle.to_degrees(),
        to_this.shift[0],
        to_this.shift[1]
    ));
    let mut all = Vec::new();
    for (name, pair) in &named {
        let ix = Index::new(pair.reference);
        let d: Vec<(f64, f64)> = pair
            .driven
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                ix.nearest(to_ref.apply(*p), 40.0)
                    .map(|n| (i as f64, n.dist))
            })
            .collect();
        let v: Vec<f64> = d.iter().map(|x| x.1).collect();
        report.push(format!(
            "fit: driven {name} line to the reference: {}, max {:.2} m; largest: {}",
            stats(&v),
            v.iter().copied().fold(0.0, f64::max),
            worst_places(&d)
        ));
        all.extend(v);
    }
    if percentile(&all, 50.0) > 0.3 || percentile(&all, 90.0) > 0.6 {
        report.push(
            "WARNING: the driven line doesn't fit the reference well. The layouts may differ \
             (or the tyres weren't on the line): check the plot."
                .into(),
        );
    }

    // the reference in this game's plane, starting at this game's line
    let start = driven_left
        .as_ref()
        .or(driven_right.as_ref())
        .and_then(|d| d.first().copied())
        .unwrap_or([0.0, 0.0]);
    let left = align::start_at(
        &ref_left
            .iter()
            .map(|&p| to_this.apply(p))
            .collect::<Vec<_>>(),
        start,
    );
    let right = align::start_at(
        &ref_right
            .iter()
            .map(|&p| to_this.apply(p))
            .collect::<Vec<_>>(),
        start,
    );
    let mut edge_laps = Vec::new();
    if let Some(i) = left_i {
        edge_laps.push(("left", i));
    }
    if let Some(i) = right_i {
        edge_laps.push(("right", i));
    }
    report.extend(checks(
        &r,
        &session.track_key,
        &edge_laps,
        half,
        &left,
        &right,
    ));
    for line in &report {
        println!("{line}");
    }
    let source = json!({
        "method": "reference aligned with driven lines",
        "reference": {
            "game": reference["game"],
            "track_key": reference["track_key"],
            "source": reference["source"],
        },
        "reference_to_this": {
            "rotation_deg": to_this.angle.to_degrees(),
            "shift_m": to_this.shift,
        },
        "car": session.car_name,
        "half_width_m": half,
        "files": file_names(&r),
        "left_lap": ll.map(lap_ref),
        "right_lap": rl.map(lap_ref),
    });
    let spacing = reference["spacing_m"].as_f64().unwrap_or(1.0);
    write_outputs(
        args, &r, session, &edge_laps, spacing, source, &left, &right, &report,
    )
}
