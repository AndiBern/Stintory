// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Takes what the apps need from `assets/tracks` (made with
//! tools/track-edges): each game's track → layout and transform, and each
//! layout's turns. The edge lines stay out (the web UI has its own copy).

use std::path::Path;

use serde_json::{Map, Value, json};

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/tracks");
    println!("cargo::rerun-if-changed={}", root.display());
    let read = |p: &Path| -> Value {
        let text = std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    };

    let mut games = Map::new();
    if let Value::Object(all) = read(&root.join("games.json")) {
        for (key, e) in all {
            games.insert(
                key,
                json!({
                    "layout": e["layout"],
                    "rotation_deg": e["rotation_deg"],
                    "shift_m": e["shift_m"],
                }),
            );
        }
    }

    let mut layouts = Map::new();
    let mut files: Vec<_> = std::fs::read_dir(root.join("layouts"))
        .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    files.sort();
    for path in files
        .iter()
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
    {
        let l = read(path);
        let turns: Vec<Value> = l["turns"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|t| {
                json!({
                    "id": t["id"],
                    "name": t["name"],
                    "direction": t["direction"],
                    "start": t["start"],
                    "apex": t["apex"],
                    "end": t["end"],
                    "sector_start": t["sector_start"],
                    "min_radius_m": t["min_radius_m"],
                })
            })
            .collect();
        if let Some(id) = l["id"].as_str() {
            layouts.insert(id.to_string(), json!(turns));
        }
    }

    let out = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("tracks.json");
    let data = json!({ "games": games, "layouts": layouts });
    std::fs::write(&out, data.to_string()).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
}
