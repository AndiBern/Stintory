// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Track data built into the apps (from `assets/tracks`, made with
//! tools/track-edges): the official turns of the tracks Stintory knows, in
//! each game's coordinates (`pos_x`, `pos_y`).

use std::sync::OnceLock;

use serde_json::Value;

/// A turn of a track, in a game's coordinates (metres).
#[derive(Debug, Clone, PartialEq)]
pub struct TrackTurn {
    /// Stays the same for the turn across versions of the data
    pub id: String,
    /// The official name; empty if not entered yet
    pub name: String,
    /// A left-hander (else a right-hander)
    pub left_hand: bool,
    /// Where the turn starts
    pub start: [f64; 2],
    /// Its apex: the tightest point
    pub apex: [f64; 2],
    /// Where the turn ends
    pub end: [f64; 2],
    /// Where its sector starts (it ends at the next turn's)
    pub sector_start: [f64; 2],
    /// Smallest radius; None for a turn on a straight
    pub min_radius_m: Option<f64>,
}

fn data() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/tracks.json")))
            .expect("the track data built in")
    })
}

/// The official turns of a track (a session's track key), in the order of
/// the layout; None if Stintory has no turns for it.
pub fn turns(track_key: &str) -> Option<Vec<TrackTurn>> {
    let d = data();
    let entry = d["games"].get(track_key)?;
    let list = d["layouts"][entry["layout"].as_str()?].as_array()?;
    if list.is_empty() {
        return None;
    }
    let a = entry["rotation_deg"].as_f64().unwrap_or(0.0).to_radians();
    let (s, c) = a.sin_cos();
    let (dx, dy) = (
        entry["shift_m"][0].as_f64().unwrap_or(0.0),
        entry["shift_m"][1].as_f64().unwrap_or(0.0),
    );
    // layout → game: turned counter-clockwise around the origin, then moved
    let place = |v: &Value| -> Option<[f64; 2]> {
        let (x, y) = (v[0].as_f64()?, v[1].as_f64()?);
        Some([c * x - s * y + dx, s * x + c * y + dy])
    };
    list.iter()
        .map(|t| {
            Some(TrackTurn {
                id: t["id"].as_str()?.to_string(),
                name: t["name"].as_str().unwrap_or("").to_string(),
                left_hand: t["direction"] == "left",
                start: place(&t["start"])?,
                apex: place(&t["apex"])?,
                end: place(&t["end"])?,
                sector_start: place(&t["sector_start"])?,
                min_radius_m: t["min_radius_m"].as_f64(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silverstone_in_both_games() {
        let lmu = turns("lmu:silverstone_grand_prix_circuit_wec:5869").expect("lmu");
        let f1 = turns("f1_25:7").expect("f1");
        assert_eq!(lmu.len(), f1.len());
        assert!(lmu.len() >= 15);
        // the same turns, in F1 25's coordinates about 46 m away
        assert_eq!(lmu[0].id, f1[0].id);
        let moved = (f1[0].apex[0] - lmu[0].apex[0]).hypot(f1[0].apex[1] - lmu[0].apex[1]);
        assert!((30.0..60.0).contains(&moved), "{moved}");
    }

    #[test]
    fn unknown_tracks_have_none() {
        assert!(turns("iracing:1").is_none());
        assert!(turns("").is_none());
    }
}
