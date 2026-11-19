// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The official turns from the track data (sy-tracks) on real laps:
//! Silverstone in LMU and F1 25. The recordings are personal data and not
//! part of the repository; without them the tests are skipped.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sy_capture::pipeline::{SpoolSource, decoder_for, recorder_config};
use sy_capture::{RawSource, RecordedLap, Recorder, RecorderOutput};
use sy_model::api::{CompareData, TurnSource};
use sy_model::{BlobHash, Lap};

/// The laps and the track key of a recording.
fn replay(path: &Path) -> (String, Vec<RecordedLap>) {
    let mut src = SpoolSource::open(path).expect("open");
    let game = src.game();
    let mut decoder = decoder_for(game).expect("decoder");
    let mut recorder = Recorder::new(recorder_config(game));
    let mut out = Vec::new();
    while let Some(r) = src.next_record(Duration::ZERO).expect("read") {
        for e in decoder.decode(&r).expect("decode") {
            out.extend(recorder.handle(e));
        }
    }
    for e in decoder.finish() {
        out.extend(recorder.handle(e));
    }
    out.extend(recorder.finish());
    let mut track = String::new();
    let mut laps = Vec::new();
    for o in out {
        match o {
            RecorderOutput::SessionStarted(s) | RecorderOutput::SessionUpdated(s) => {
                track = s.track_key;
            }
            RecorderOutput::Lap(l) => laps.push(*l),
            RecorderOutput::SessionEnded(_) => {}
        }
    }
    (track, laps)
}

/// The two fastest full laps (or the only one) of the first recording in
/// `dir` on `track`, compared with the track's turns.
fn compare(dir: &str, track: &str) -> Option<(CompareData, Vec<u32>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../telemetry_examples")
        .join(dir);
    for path in std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
    {
        if path.extension().is_none_or(|x| x != "syraw") {
            continue;
        }
        let (key, laps) = replay(&path);
        if key != track {
            continue;
        }
        let mut full: Vec<&RecordedLap> = laps
            .iter()
            .filter(|l| {
                let f = l.lap.flags;
                l.lap.lap_time_ms.is_some() && !f.out_lap && !f.in_lap && !f.incomplete
            })
            .collect();
        full.sort_by_key(|l| l.lap.lap_time_ms);
        full.truncate(2);
        if full.is_empty() {
            continue;
        }
        let meta: Vec<Lap> = full
            .iter()
            .map(|l| l.lap.clone().into_lap(BlobHash::of(b"test"), 60.0, 0))
            .collect();
        let refs: Vec<_> = meta.iter().zip(full.iter().map(|l| &l.telemetry)).collect();
        let times = full
            .iter()
            .map(|l| l.lap.lap_time_ms.unwrap_or(0))
            .collect();
        return Some((
            sy_analysis::compare_on_track(&refs, 2.0, Some(track)).expect("compare"),
            times,
        ));
    }
    None
}

#[test]
fn silverstone_turns_from_the_track_data() {
    let lmu_key = "lmu:silverstone_grand_prix_circuit_wec:5869";
    let mut apexes: Vec<Vec<(String, f32)>> = Vec::new();
    for (dir, key) in [("LMU", lmu_key), ("F125", "f1_25:7")] {
        let Some((data, times)) = compare(dir, key) else {
            eprintln!("no {key} recording, skipped");
            return;
        };
        let report = data.turns.expect("turns");
        let track = sy_tracks::turns(key).expect("track data");
        assert_eq!(report.source, TurnSource::Track, "{key}");
        assert_eq!(report.turns.len(), track.len(), "{key}");
        // numbered in driving order from the start/finish line
        for (i, t) in report.turns.iter().enumerate() {
            assert_eq!(t.number, i as u32 + 1);
            assert!(t.id.is_some());
            assert!(t.segment_start_m <= t.apex_m && t.start_m <= t.apex_m && t.apex_m <= t.end_m);
        }
        // the segments add up to the lap
        for (lap, ms) in report.laps.iter().zip(&times) {
            let sum: f32 = lap.turns.iter().filter_map(|s| s.time_s).sum();
            let lap_s = *ms as f32 / 1000.0;
            eprintln!("{key}: segments {sum:.3} s, lap {lap_s:.3} s");
            assert!((sum - lap_s).abs() < 0.1, "{key}: {sum} vs {lap_s}");
        }
        apexes.push(
            report
                .turns
                .iter()
                .map(|t| (t.id.clone().unwrap_or_default(), t.apex_m))
                .collect(),
        );
    }
    // the same turns in both games, apart by the difference of the start lines
    let offsets: Vec<f32> = apexes[0]
        .iter()
        .filter_map(|(id, a)| apexes[1].iter().find(|(j, _)| j == id).map(|(_, b)| a - b))
        .collect();
    eprintln!("apex offsets LMU - F1: {offsets:?}");
    let mut sorted = offsets.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2];
    assert!(offsets.len() == apexes[0].len());
    assert!(
        offsets.iter().all(|o| (o - median).abs() < 25.0),
        "{offsets:?}"
    );
}

/// Monza's Curva Grande layout: Monza without the first chicane (a copy of
/// the GP layout with that stretch driven, `track-edges patch`).
#[test]
fn monza_curva_grande_without_the_first_chicane() {
    let key = "lmu:monza_curva_grande_circuit:5745";
    let Some((data, times)) = compare("LMU", key) else {
        eprintln!("no {key} recording, skipped");
        return;
    };
    let report = data.turns.expect("turns");
    assert_eq!(report.source, TurnSource::Track);
    let names: Vec<&str> = report
        .turns
        .iter()
        .filter_map(|t| t.name.as_deref())
        .collect();
    eprintln!("{names:?}");
    assert!(!names.contains(&"Prima Variante"));
    assert_eq!(names.first(), Some(&"Biassono"));
    for (lap, ms) in report.laps.iter().zip(&times) {
        let sum: f32 = lap.turns.iter().filter_map(|s| s.time_s).sum();
        let lap_s = *ms as f32 / 1000.0;
        eprintln!("segments {sum:.3} s, lap {lap_s:.3} s");
        assert!((sum - lap_s).abs() < 0.1, "{sum} vs {lap_s}");
    }
}
