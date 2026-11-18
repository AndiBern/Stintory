// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The track data files (see README.md):
//! - `layouts/<id>.json`: one real layout's edge lines, in the coordinates of
//!   the game it was driven in
//! - `games.json`: each game's track key → layout + transform from the
//!   layout's coordinates to the game's

use std::fmt::Write;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::geom::P;

pub struct Layout {
    pub id: String,
    pub name: String,
    pub spacing_m: f64,
    pub source: Value,
    pub left: Vec<P>,
    pub right: Vec<P>,
    /// The official turns (made with `turns`), in the layout's coordinates
    pub turns: Vec<Value>,
    /// Apexes of detected turns deleted by hand: `turns` doesn't add them
    /// again
    pub turns_removed: Vec<P>,
}

/// Layout ids: lower-case letters, digits and dashes.
pub fn check_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "layout id {id:?}: use lower-case letters, digits and dashes (e.g. silverstone-gp)"
        ))
    }
}

pub fn layout_path(dir: &Path, id: &str) -> PathBuf {
    dir.join("layouts").join(format!("{id}.json"))
}

fn games_path(dir: &Path) -> PathBuf {
    dir.join("games.json")
}

fn points(doc: &Value, key: &str, path: &Path) -> Result<Vec<P>, String> {
    doc[key]
        .as_array()
        .ok_or(format!("{}: no {key} edge", path.display()))?
        .iter()
        .map(|p| match (p[0].as_f64(), p[1].as_f64()) {
            (Some(x), Some(y)) => Ok([x, y]),
            _ => Err(format!("{}: bad point in {key}", path.display())),
        })
        .collect()
}

pub fn read_layout(dir: &Path, id: &str) -> Result<Layout, String> {
    let path = layout_path(dir, id);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if doc["format"] != 1 {
        return Err(format!("{}: not a layout of format 1", path.display()));
    }
    Ok(Layout {
        id: id.to_string(),
        name: doc["name"].as_str().unwrap_or(id).to_string(),
        spacing_m: doc["spacing_m"].as_f64().unwrap_or(1.0),
        source: doc["source"].clone(),
        left: points(&doc, "left", &path)?,
        right: points(&doc, "right", &path)?,
        turns: doc["turns"].as_array().cloned().unwrap_or_default(),
        turns_removed: points(&doc, "turns_removed", &path).unwrap_or_default(),
    })
}

fn line(out: &mut String, key: &str, p: &[P], last: bool) {
    let _ = writeln!(out, "  \"{key}\": [");
    for (i, q) in p.iter().enumerate() {
        let comma = if i + 1 < p.len() { "," } else { "" };
        let _ = writeln!(out, "    [{:.2}, {:.2}]{comma}", q[0], q[1]);
    }
    let _ = writeln!(out, "  ]{}", if last { "" } else { "," });
}

/// Writes a layout: the header pretty-printed, one point per line (readable
/// diffs when a layout is driven again).
pub fn write_layout(dir: &Path, l: &Layout) -> Result<PathBuf, String> {
    let path = layout_path(dir, &l.id);
    let mut head = json!({
        "format": 1,
        "id": l.id,
        "name": l.name,
        "plane": "pos_x/pos_y of the source game, metres",
        "spacing_m": l.spacing_m,
        "source": l.source,
        "turns": l.turns,
    });
    if !l.turns_removed.is_empty() {
        head["turns_removed"] = json!(
            l.turns_removed
                .iter()
                .map(|p| [round_to(p[0], 2), round_to(p[1], 2)])
                .collect::<Vec<_>>()
        );
    }
    let head = serde_json::to_string_pretty(&head).map_err(|e| e.to_string())?;
    // reopen the object to append the point lists
    let mut out = head.trim_end().trim_end_matches('}').trim_end().to_string();
    out.push_str(",\n");
    line(&mut out, "left", &l.left, false);
    line(&mut out, "right", &l.right, true);
    out.push_str("}\n");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&path, out).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

pub fn read_games(dir: &Path) -> Result<Map<String, Value>, String> {
    let path = games_path(dir);
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(Value::Object(m)) => Ok(m),
            Ok(_) => Err(format!("{}: not a JSON object", path.display())),
            Err(e) => Err(format!("{}: {e}", path.display())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Writes the mapping, sorted by track key.
pub fn write_games(dir: &Path, games: &Map<String, Value>) -> Result<PathBuf, String> {
    let path = games_path(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let text = serde_json::to_string_pretty(games).map_err(|e| e.to_string())? + "\n";
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Rounds for the files: centimetres for points and shifts, 1/10000 degree
/// for rotations (2 mm at 1 km).
pub fn round_to(v: f64, digits: i32) -> f64 {
    let f = 10f64.powi(digits);
    (v * f).round() / f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert!(check_id("silverstone-gp").is_ok());
        assert!(check_id("Silverstone").is_err());
        assert!(check_id("../x").is_err());
        assert!(check_id("").is_err());
    }

    #[test]
    fn layout_round_trip() {
        let dir = std::env::temp_dir().join(format!("track-edges-test-{}", std::process::id()));
        let l = Layout {
            id: "test-gp".into(),
            name: "Test GP".into(),
            spacing_m: 1.0,
            source: json!({ "game": "lmu" }),
            left: vec![[1.0, 2.0], [3.25, -4.5]],
            right: vec![[5.0, 6.0]],
            turns: vec![json!({ "id": "abbey", "name": "Abbey" })],
            turns_removed: vec![[7.5, -8.25]],
        };
        write_layout(&dir, &l).unwrap();
        let back = read_layout(&dir, "test-gp").unwrap();
        assert_eq!(back.name, "Test GP");
        assert_eq!(back.left, l.left);
        assert_eq!(back.right, l.right);
        assert_eq!(back.source["game"], "lmu");
        assert_eq!(back.turns, l.turns);
        assert_eq!(back.turns_removed, l.turns_removed);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
