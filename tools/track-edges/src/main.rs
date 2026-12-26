// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Builds a track's edge lines from two driven laps: one with the left
//! tyres on the left white line, one with the right tyres on the right line.
//! `align` moves existing edges into another game's coordinates using one
//! such lap there. See `README.md` next to this crate for the process.

mod align;
mod data;
mod geom;
mod lmu;
mod patch;
mod svg;
mod turns;
mod view;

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
  track-edges build <file.syraw>... --layout <id> --left <lap> --right <lap> --half-width <m>
                    [--name <text>] [--replace] [--data <dir>] [--svg <check.svg>] [--spacing <m>]
  track-edges align <file.syraw>... --layout <id> [--left <lap>] [--right <lap>] --half-width <m>
                    [--data <dir>] [--svg <check.svg>]
  track-edges turns <file.syraw>... --layout <id> [--data <dir>]
  track-edges patch <file.syraw>... --from <id> --layout <id> --left <lap> --right <lap>
                    --half-width <m> [--places <n,n,...>] [--left-places <n,n,...>]
                    [--right-places <n,n,...>] [--name <text>] [--replace] [--data <dir>]
                    [--svg <check.svg>]
  track-edges view  [<file.syraw>...] --layout <id> [--half-width <m>] [--data <dir>] [--port <n>]

<lap> is the number in the first column of `track-edges laps`.
--half-width: distance from the car's centre to the outer edge of its tyres.
--layout: the layout's id (file name in <dir>/layouts), e.g. silverstone-gp.
--data: the track data folder (default: assets/tracks).";

/// Options without a value.
const SWITCHES: &[&str] = &["--replace"];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("laps") => load(files_of(&args[1..])).map(|r| list(&r)),
        Some("build") => build(&args[1..]),
        Some("align") => align_cmd(&args[1..]),
        Some("view") => view::view(&args[1..]),
        Some("turns") => turns::turns(&args[1..]),
        Some("patch") => patch::patch(&args[1..]),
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
    /// Day the session started (YYYY-MM-DD)
    date: String,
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
    /// Brake and throttle (0–1) at each position, NaN without data
    brake: Vec<f64>,
    throttle: Vec<f64>,
    /// Gear at each position (-1 reverse), NaN without data
    gear: Vec<f64>,
    /// Surface under each wheel (FL, FR, RL, RR) at each position: true =
    /// off the tarmac (kerb, grass, gravel …); None if the game has no
    /// such channel
    off_tarmac: Option<[Vec<bool>; 4]>,
    /// Kerb (rumble strip) under each wheel, like `off_tarmac`
    kerb: Option<[Vec<bool>; 4]>,
}

/// The per-wheel surface channels of a game, with the values that mean
/// tarmac and kerb.
fn surface_channels(game: GameId) -> Option<(&'static str, &'static [i64], i64)> {
    match game {
        // 0 dry, 1 wet, 2 grass, 3 dirt, 4 gravel, 5 rumble strip, 6 special
        GameId::Lmu => Some(("lmu.surface_", &[0, 1, 6], 5)),
        // 0 tarmac, 1 rumble strip, 4 gravel, 7 grass, …
        GameId::F1_25 => Some(("f1.surface_", &[0], 1)),
        GameId::Iracing => None,
    }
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
        if SWITCHES.contains(&args[i].as_str()) {
            i += 1;
        } else if args[i].starts_with("--") {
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
                    date: s.started_at.date().to_string(),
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
                let game = sessions
                    .get(*session_index.get(&l.lap.session_id).unwrap_or(&0))
                    .map(|s: &SessionInfo| s.game);
                let surface = game.and_then(surface_channels).and_then(|(prefix, _, _)| {
                    let w: Vec<Vec<f64>> = ["fl", "fr", "rl", "rr"]
                        .iter()
                        .map(|w| ch(&format!("{prefix}{w}")))
                        .collect();
                    w.iter().all(|c| !c.is_empty()).then_some(w)
                });
                let (tarmac, kerb_value) = game
                    .and_then(surface_channels)
                    .map_or((&[][..], -1), |(_, t, k)| (t, k));
                let (brake_ch, throttle_ch) = (ch(names::BRAKE), ch(names::THROTTLE));
                let gear_ch = ch(names::GEAR);
                let mut pos = Vec::new();
                let mut speed = Vec::new();
                let mut brake = Vec::new();
                let mut throttle = Vec::new();
                let mut gear = Vec::new();
                let mut off: [Vec<bool>; 4] = Default::default();
                let mut kerb: [Vec<bool>; 4] = Default::default();
                for i in 0..x.len().min(y.len()) {
                    if x[i].is_finite() && y[i].is_finite() {
                        pos.push([x[i], y[i]]);
                        speed.push(v.get(i).copied().unwrap_or(f64::NAN));
                        brake.push(brake_ch.get(i).copied().unwrap_or(f64::NAN));
                        throttle.push(throttle_ch.get(i).copied().unwrap_or(f64::NAN));
                        gear.push(gear_ch.get(i).copied().unwrap_or(f64::NAN));
                        if let Some(w) = &surface {
                            for k in 0..4 {
                                let s = w[k].get(i).copied().unwrap_or(f64::NAN);
                                let known = s.is_finite();
                                let s = s as i64;
                                off[k].push(known && !tarmac.contains(&s));
                                kerb[k].push(known && s == kerb_value);
                            }
                        }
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
                    brake,
                    throttle,
                    gear,
                    off_tarmac: surface.is_some().then_some(off),
                    kerb: surface.is_some().then_some(kerb),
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
/// moved sideways by the half width (to the left for the left edge). Also
/// the metres along the edge where the car had reversed.
///
/// While reversing, the direction of travel points backwards and the side
/// would flip, so the samples in reverse gear are left out and each stretch
/// driven forward gets its own edge. Where the car went on after reversing,
/// its edge replaces what the stretch before it went beyond that point:
/// the car was reversed because it couldn't stay on the line.
fn edge_from(lap: &LapInfo, side: f64, half_width: f64, spacing: f64) -> (Vec<P>, Vec<f64>) {
    let mut out: Vec<P> = Vec::new();
    let mut reversals = Vec::new();
    for run in forward_runs(lap) {
        // fine, even spacing first so the direction is taken over ~1.5 m
        let fine = resample(&run, 0.25);
        if fine.len() < 2 {
            continue;
        }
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
        if !out.is_empty() {
            let (start, ahead) = (shifted[0], dir[0]);
            let mut cut = 0.0;
            while out.len() > 1
                && cut < MAX_REVERSE_M
                && dot(sub(out[out.len() - 1], start), ahead) > 0.0
            {
                let p = out.pop().expect("more than one point");
                cut += dist(p, out[out.len() - 1]);
            }
            reversals.push(length(&out));
        }
        out.extend(shifted);
    }
    (resample(&out, spacing), reversals)
}

/// How far back a stretch driven after reversing may replace the edge.
const MAX_REVERSE_M: f64 = 30.0;

/// The stretches of a lap driven forward: the moving samples, split where
/// the car was in reverse gear.
fn forward_runs(lap: &LapInfo) -> Vec<Vec<P>> {
    let mut runs: Vec<Vec<P>> = vec![Vec::new()];
    for (i, &p) in lap.pos.iter().enumerate() {
        if lap.gear.get(i).is_some_and(|g| *g < 0.0) {
            if runs.last().is_some_and(|r| !r.is_empty()) {
                runs.push(Vec::new());
            }
            continue;
        }
        let v = lap.speed[i];
        if !v.is_finite() || v > 1.0 {
            runs.last_mut().expect("one run").push(p);
        }
    }
    runs.retain(|r| r.len() >= 2);
    runs
}

/// Report line for the places where an edge lap reversed.
fn reversal_note(name: &str, reversals: &[f64]) -> Option<String> {
    (!reversals.is_empty()).then(|| {
        let at: Vec<String> = reversals.iter().map(|m| format!("{m:.0} m")).collect();
        format!(
            "{name} lap: reversed at {} (along the edge); the edge there follows the drive after \
             reversing: check it in the plot",
            at.join(", ")
        )
    })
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

fn write_svg(
    args: &[String],
    r: &Recording,
    track_key: &str,
    edge_laps: &[(&str, usize)],
    [left, right]: [&[P]; 2],
    marks: &[svg::Mark],
    report: &[String],
) -> Result<(), String> {
    if let Some(path) = arg::<PathBuf>(args, "--svg")? {
        let laps: Vec<&[P]> = other_laps(r, track_key, edge_laps)
            .map(|l| l.pos.as_slice())
            .collect();
        let game: Vec<P> = r.game_edges.iter().map(|e| e.point).collect();
        std::fs::write(&path, svg::render(left, right, &laps, &game, marks, report))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        println!("wrote {}", path.display());
    }
    Ok(())
}

fn data_dir(args: &[String]) -> Result<PathBuf, String> {
    Ok(arg(args, "--data")?.unwrap_or_else(|| PathBuf::from("assets/tracks")))
}

/// Where a layout or a mapping came from.
fn source_info(
    r: &Recording,
    session: &SessionInfo,
    method: &str,
    half: f64,
    ll: Option<&LapInfo>,
    rl: Option<&LapInfo>,
) -> Value {
    let lap_ref = |l: &LapInfo| json!({ "session": l.session, "lap": l.number });
    json!({
        "method": method,
        "game": session.game.as_str(),
        "track_key": session.track_key,
        "track_name": session.track_name,
        "car": session.car_name,
        "half_width_m": half,
        "date": session.date,
        "files": r
            .files
            .iter()
            .filter_map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect::<Vec<_>>(),
        "left_lap": ll.map(lap_ref),
        "right_lap": rl.map(lap_ref),
    })
}

fn build(args: &[String]) -> Result<(), String> {
    let id: String = required(args, "--layout")?;
    data::check_id(&id)?;
    let left_i: usize = required(args, "--left")?;
    let right_i: usize = required(args, "--right")?;
    let half: f64 = required(args, "--half-width")?;
    let spacing: f64 = arg(args, "--spacing")?.unwrap_or(1.0);
    let replace = args.iter().any(|a| a == "--replace");
    let dir = data_dir(args)?;
    if data::layout_path(&dir, &id).exists() && !replace {
        return Err(format!(
            "layout {id} exists already; add --replace to drive it again \
             (other games' entries for it then need `align` again)"
        ));
    }
    let r = load(files_of(args))?;
    let (ll, rl) = (lap(&r, left_i)?, lap(&r, right_i)?);
    let session = &r.sessions[ll.session];
    if r.sessions[rl.session].track_key != session.track_key {
        return Err("the two laps are on different tracks".into());
    }
    check_sides(ll, rl, left_i, right_i)?;

    let (left, left_rev) = edge_from(ll, 1.0, half, spacing);
    let (right, right_rev) = edge_from(rl, -1.0, half, spacing);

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
    report.extend(reversal_note("left", &left_rev));
    report.extend(reversal_note("right", &right_rev));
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

    let source = source_info(
        &r,
        session,
        "driven, tyres on the white line",
        half,
        Some(ll),
        Some(rl),
    );
    let name: String = arg(args, "--name")?.unwrap_or_else(|| session.track_name.clone());
    // new lines, maybe in another game's coordinates: the turns are made again
    if replace && data::read_layout(&dir, &id).is_ok_and(|old| !old.turns.is_empty()) {
        println!("the turns of {id} were removed; run `turns` for it again");
    }
    let layout = data::Layout {
        id: id.clone(),
        name,
        spacing_m: spacing,
        source: source.clone(),
        left: left.clone(),
        right: right.clone(),
        turns: Vec::new(),
        turns_removed: Vec::new(),
    };
    println!("wrote {}", data::write_layout(&dir, &layout)?.display());

    let mut games = data::read_games(&dir)?;
    // a new geometry: other games' transforms pointed at the old one
    let stale: Vec<String> = games
        .iter()
        .filter(|(k, v)| v["layout"] == id.as_str() && **k != session.track_key)
        .map(|(k, _)| k.clone())
        .collect();
    for k in &stale {
        games.remove(k);
        println!("removed {k}: it pointed at the old {id}; run `align` for it again");
    }
    if let Some(old) = games.get(&session.track_key)
        && old["layout"] != id.as_str()
    {
        println!(
            "{} pointed at layout {}; it now points at {id}",
            session.track_key,
            old["layout"].as_str().unwrap_or("?")
        );
    }
    games.insert(
        session.track_key.clone(),
        json!({
            "layout": id,
            "rotation_deg": 0.0,
            "shift_m": [0.0, 0.0],
            "fit": null,
            "source": source,
        }),
    );
    println!("wrote {}", data::write_games(&dir, &games)?.display());
    write_svg(
        args,
        &r,
        &session.track_key,
        &edge_laps,
        [&left, &right],
        &[],
        &report,
    )
}

/// Where along a driven edge it differs most from the layout: up to three
/// places at least 100 m apart, as (metres after the line, distance).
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
    let id: String = required(args, "--layout")?;
    data::check_id(&id)?;
    let dir = data_dir(args)?;
    let layout = data::read_layout(&dir, &id)?;
    let left_i: Option<usize> = arg(args, "--left")?;
    let right_i: Option<usize> = arg(args, "--right")?;
    let half: f64 = required(args, "--half-width")?;
    if left_i.is_none() && right_i.is_none() {
        return Err(format!("give --left, --right or both\n\n{USAGE}"));
    }
    let r = load(files_of(args))?;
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
    let notes: Vec<String> = [("left", &driven_left), ("right", &driven_right)]
        .into_iter()
        .filter_map(|(name, e)| e.as_ref().and_then(|e| reversal_note(name, &e.1)))
        .collect();
    let driven_left = driven_left.map(|e| e.0);
    let driven_right = driven_right.map(|e| e.0);
    let mut named: Vec<(&str, align::Pair<'_>)> = Vec::new();
    if let Some(d) = &driven_left {
        named.push((
            "left",
            align::Pair {
                driven: d,
                reference: &layout.left,
            },
        ));
    }
    if let Some(d) = &driven_right {
        named.push((
            "right",
            align::Pair {
                driven: d,
                reference: &layout.right,
            },
        ));
    }
    let pairs: Vec<align::Pair<'_>> = named.iter().map(|n| n.1).collect();
    let to_layout = align::align(&pairs);

    // same driving direction?
    let turn = align::Rigid {
        angle: to_layout.angle,
        shift: [0.0, 0.0],
    };
    let mut along = Vec::new();
    for pair in &pairs {
        let ix = Index::new(pair.reference);
        let dir = tangents(pair.driven, 3);
        for (p, t) in pair.driven.iter().zip(&dir).step_by(10) {
            if let Some(n) = ix.nearest(to_layout.apply(*p), 40.0) {
                along.push(dot(turn.apply(*t), ix.direction(n.seg)));
            }
        }
    }
    if percentile(&along, 50.0) < 0.0 {
        return Err(format!("layout {id} runs the other way round"));
    }

    let to_game = to_layout.inverse();
    let mut report = vec![header(session)];
    report.extend(notes);
    report.push(format!(
        "layout: {id} · {} (driven in {})",
        layout.name,
        layout.source["game"].as_str().unwrap_or("?")
    ));
    report.push(format!(
        "fit: layout turned by {:.3}° and moved by {:.1} / {:.1} m",
        to_game.angle.to_degrees(),
        to_game.shift[0],
        to_game.shift[1]
    ));
    let mut all = Vec::new();
    for (name, pair) in &named {
        let ix = Index::new(pair.reference);
        let d: Vec<(f64, f64)> = pair
            .driven
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                ix.nearest(to_layout.apply(*p), 40.0)
                    .map(|n| (i as f64, n.dist))
            })
            .collect();
        let v: Vec<f64> = d.iter().map(|x| x.1).collect();
        report.push(format!(
            "fit: driven {name} line to the layout: {}, max {:.2} m; largest: {}",
            stats(&v),
            v.iter().copied().fold(0.0, f64::max),
            worst_places(&d)
        ));
        all.extend(v);
    }
    let (median, p90) = (percentile(&all, 50.0), percentile(&all, 90.0));
    if median > 0.3 || p90 > 0.6 {
        report.push(
            "WARNING: the driven line doesn't fit the layout well. The layouts may differ \
             (or the tyres weren't on the line): check the plot."
                .into(),
        );
    }

    // the layout in this game's plane, for the checks and the plot
    let left: Vec<P> = layout.left.iter().map(|&p| to_game.apply(p)).collect();
    let right: Vec<P> = layout.right.iter().map(|&p| to_game.apply(p)).collect();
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

    let mut games = data::read_games(&dir)?;
    if let Some(old) = games.get(&session.track_key) {
        println!(
            "{} pointed at layout {} already; replaced",
            session.track_key,
            old["layout"].as_str().unwrap_or("?")
        );
    }
    games.insert(
        session.track_key.clone(),
        json!({
            "layout": id,
            "rotation_deg": data::round_to(to_game.angle.to_degrees(), 4),
            "shift_m": [data::round_to(to_game.shift[0], 2), data::round_to(to_game.shift[1], 2)],
            "fit": { "median_m": data::round_to(median, 2), "p90_m": data::round_to(p90, 2) },
            "source": source_info(&r, session, "aligned with driven lines", half, ll, rl),
        }),
    );
    println!("wrote {}", data::write_games(&dir, &games)?.display());
    write_svg(
        args,
        &r,
        &session.track_key,
        &edge_laps,
        [&left, &right],
        &[],
        &report,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lap through `pos` at 5 m/s, in `gear` at each sample.
    fn lap(pos: Vec<P>, gear: Vec<f64>) -> LapInfo {
        let n = pos.len();
        LapInfo {
            session: 0,
            number: 1,
            flags: LapFlags::default(),
            time_s: 0.0,
            pos,
            speed: vec![5.0; n],
            brake: vec![f64::NAN; n],
            throttle: vec![f64::NAN; n],
            gear,
            off_tarmac: None,
            kerb: None,
        }
    }

    fn line(from: P, to: P, step: f64) -> Vec<P> {
        let n = (dist(from, to) / step).round() as usize;
        (0..n)
            .map(|i| {
                let f = i as f64 / n as f64;
                [
                    from[0] + (to[0] - from[0]) * f,
                    from[1] + (to[1] - from[1]) * f,
                ]
            })
            .collect()
    }

    #[test]
    fn edge_without_reversing() {
        let pos = line([0.0, 0.0], [100.0, 0.0], 0.05);
        let n = pos.len();
        let (edge, rev) = edge_from(&lap(pos, vec![2.0; n]), 1.0, 1.0, 1.0);
        assert!(rev.is_empty());
        assert!(edge.iter().all(|p| (p[1] - 1.0).abs() < 1e-9));
        assert!((length(&edge) - 99.95).abs() < 1.0);
    }

    #[test]
    fn reversing_keeps_the_side_and_the_drive_after_it() {
        // forward to x = 50, running 0.6 m wide over the last 4 m, back to
        // x = 46 in reverse gear, then on along the line
        let mut pos = line([0.0, 0.0], [46.0, 0.0], 0.05);
        pos.extend(line([46.0, 0.0], [50.0, -0.6], 0.05));
        let fwd = pos.len();
        pos.extend(line([50.0, -0.6], [46.0, 0.0], 0.05));
        let back = pos.len() - fwd;
        pos.extend(line([46.0, 0.0], [100.0, 0.0], 0.05));
        let mut gear = vec![2.0; pos.len()];
        gear[fwd..fwd + back].fill(-1.0);
        let (edge, rev) = edge_from(&lap(pos, gear), 1.0, 1.0, 1.0);

        assert_eq!(rev.len(), 1);
        assert!((rev[0] - 46.0).abs() < 1.0, "reversed at {}", rev[0]);
        // on the left line all the way, never back and never to the right
        for w in edge.windows(2) {
            assert!(w[1][0] > w[0][0], "goes back at {:?}", w[1]);
        }
        let worst = edge.iter().map(|p| (p[1] - 1.0).abs()).fold(0.0, f64::max);
        assert!(worst < 0.15, "up to {worst} m off the line");
        assert!((length(&edge) - 100.0).abs() < 1.5);
    }
}
