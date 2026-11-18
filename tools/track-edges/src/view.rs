// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `view`: a read-only page on 127.0.0.1 with a layout, the laps of some
//! recordings, where wheels went off the tarmac, the game's own edge (LMU)
//! and places that look wrong. A background image can be loaded in the page
//! for reference; it stays in the browser.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

use serde_json::{Value, json};

use crate::align::Rigid;
use crate::data::{self, Layout};
use crate::geom::{Index, P, dist, left_normal, percentile, resample, tangents};
use crate::{LapInfo, Recording, arg, files_of, flags, load, required};

const PAGE: &str = include_str!("view.html");

/// A place that looks wrong, found along the layout's left edge.
struct Spot {
    kind: &'static str,
    at: P,
    /// metres along the left edge from its start
    along_m: f64,
    text: String,
}

fn round2(p: P) -> [f64; 2] {
    [data::round_to(p[0], 2), data::round_to(p[1], 2)]
}

fn line(p: &[P]) -> Vec<[f64; 2]> {
    p.iter().map(|&q| round2(q)).collect()
}

/// A flagged position: index on the left edge, value, lap, where.
struct Hit {
    i: usize,
    value: f64,
    lap: usize,
    at: P,
}

/// Flagged positions grouped into places: 25 m bins along the left edge,
/// neighbouring bins merged.
struct Group {
    /// the largest value, its index on the left edge and where it is
    max: f64,
    i: usize,
    at: P,
    laps: Vec<usize>,
}

fn group(hits: &[Hit], spacing: f64) -> Vec<Group> {
    let bin = |i: usize| ((i as f64 * spacing) / 25.0) as usize;
    let mut by_bin: std::collections::BTreeMap<usize, Group> = Default::default();
    for h in hits {
        let g = by_bin.entry(bin(h.i)).or_insert(Group {
            max: f64::MIN,
            i: h.i,
            at: h.at,
            laps: Vec::new(),
        });
        if h.value > g.max {
            (g.max, g.i, g.at) = (h.value, h.i, h.at);
        }
        if !g.laps.contains(&h.lap) {
            g.laps.push(h.lap);
        }
    }
    let mut out: Vec<Group> = Vec::new();
    let mut last_bin = None;
    for (b, g) in by_bin {
        match (out.last_mut(), last_bin) {
            (Some(o), Some(lb)) if b == lb + 1 => {
                if g.max > o.max {
                    (o.max, o.i, o.at) = (g.max, g.i, g.at);
                }
                for l in g.laps {
                    if !o.laps.contains(&l) {
                        o.laps.push(l);
                    }
                }
            }
            _ => out.push(g),
        }
        last_bin = Some(b);
    }
    out
}

/// Signed distance of a point from the track: positive = beyond an edge
/// (outside), negative = inside, with the index on the left edge nearest to
/// the point.
fn outside(p: P, li: &Index<'_>, ri: &Index<'_>) -> Option<(f64, usize)> {
    let a = li.nearest(p, 80.0)?;
    let b = ri.nearest(p, 80.0)?;
    let w = dist(a.point, b.point);
    let s = if b.dist > w && a.dist < b.dist {
        a.dist
    } else if a.dist > w && b.dist < a.dist {
        b.dist
    } else {
        -a.dist.min(b.dist)
    };
    Some((s, a.seg))
}

/// Where the wheels went from the tarmac onto a kerb or off the track:
/// (position of the wheel, lap index, kerb?).
fn contacts(lap: &LapInfo, half: f64) -> Vec<(P, bool)> {
    let (Some(off), Some(kerb)) = (&lap.off_tarmac, &lap.kerb) else {
        return Vec::new();
    };
    let dir = tangents(&lap.pos, 3);
    let mut out = Vec::new();
    // left wheels: FL, RL; right wheels: FR, RR
    for (w, side) in [(0, 1.0), (1, -1.0), (2, 1.0), (3, -1.0)] {
        for i in 1..lap.pos.len() {
            if off[w][i] && !off[w][i - 1] {
                let n = left_normal(dir[i]);
                let p = lap.pos[i];
                out.push((
                    [p[0] + side * half * n[0], p[1] + side * half * n[1]],
                    kerb[w][i],
                ));
            }
        }
    }
    out
}

/// What the page shows, in the coordinates of the recordings' game (or of
/// the layout's own game without recordings).
fn collect(
    layout: &Layout,
    r: Option<&Recording>,
    track: Option<(&str, &Value)>,
    half: f64,
) -> Value {
    let to_game = track.map_or(
        Rigid {
            angle: 0.0,
            shift: [0.0, 0.0],
        },
        |(_, e)| Rigid {
            angle: e["rotation_deg"].as_f64().unwrap_or(0.0).to_radians(),
            shift: [
                e["shift_m"][0].as_f64().unwrap_or(0.0),
                e["shift_m"][1].as_f64().unwrap_or(0.0),
            ],
        },
    );
    let left: Vec<P> = layout.left.iter().map(|&p| to_game.apply(p)).collect();
    let right: Vec<P> = layout.right.iter().map(|&p| to_game.apply(p)).collect();
    let (li, ri) = (Index::new(&left), Index::new(&right));
    let mut spots: Vec<Spot> = Vec::new();
    let along = |i: usize| i as f64 * layout.spacing_m;

    // gaps in the edges
    for (name, e) in [("left", &left), ("right", &right)] {
        for w in e.windows(2) {
            let d = dist(w[0], w[1]);
            if d > 3.0 * layout.spacing_m {
                let at = li.nearest(w[0], 80.0).map_or(0, |n| n.seg);
                spots.push(Spot {
                    kind: "gap",
                    at: w[0],
                    along_m: along(at),
                    text: format!("gap of {d:.1} m in the {name} edge"),
                });
            }
        }
    }

    let mut laps_json = Vec::new();
    let mut contacts_json = Vec::new();
    let mut game_edges_json = Vec::new();
    if let (Some(r), Some((track_key, entry))) = (r, track) {
        // the laps the layout or this game's entry were driven with
        let edge_lap = |l: &LapInfo| -> Option<&'static str> {
            let src = &entry["source"];
            let file_used = src["files"].as_array().is_some_and(|fs| {
                r.files.iter().any(|f| {
                    let n = f.file_name().map(|n| n.to_string_lossy().into_owned());
                    fs.iter().any(|x| x.as_str() == n.as_deref())
                })
            });
            if !file_used {
                return None;
            }
            for (side, key) in [
                ("left edge lap", "left_lap"),
                ("right edge lap", "right_lap"),
            ] {
                let s = &src[key];
                if s["session"].as_u64() == Some(l.session as u64)
                    && s["lap"].as_u64() == Some(u64::from(l.number))
                {
                    return Some(side);
                }
            }
            None
        };

        let mut beyond: Vec<Hit> = Vec::new();
        let mut inside_kerb: Vec<Hit> = Vec::new();
        let mut kerbs: Vec<P> = Vec::new();
        let mut hot = 0;
        for (k, l) in r.laps.iter().enumerate() {
            if r.sessions[l.session].track_key != track_key {
                continue;
            }
            let role = edge_lap(l);
            let is_hot =
                role.is_none() && !l.flags.out_lap && !l.flags.in_lap && !l.flags.incomplete;
            if is_hot {
                hot += 1;
                for (p, v) in l.pos.iter().zip(&l.speed) {
                    if v.is_finite() && *v < 10.0 {
                        continue;
                    }
                    // the car's centre more than 0.5 m beyond: the outer
                    // tyres about 1.5 m off
                    if let Some((s, i)) = outside(*p, &li, &ri)
                        && s > 0.5
                    {
                        beyond.push(Hit {
                            i,
                            value: s,
                            lap: k,
                            at: *p,
                        });
                    }
                }
            }
            for (p, is_kerb) in contacts(l, half) {
                contacts_json.push(json!({ "lap": k, "at": round2(p), "kerb": is_kerb }));
                if is_kerb {
                    kerbs.push(p);
                }
                // a kerb well inside the track: the edge may be too far out
                if is_hot
                    && is_kerb
                    && let Some((s, i)) = outside(p, &li, &ri)
                    && s < -1.0
                {
                    inside_kerb.push(Hit {
                        i,
                        value: -s,
                        lap: k,
                        at: p,
                    });
                }
            }
            let avg =
                l.speed.iter().filter(|v| v.is_finite()).sum::<f64>() / l.speed.len().max(1) as f64;
            laps_json.push(json!({
                "index": k,
                "session": l.session,
                "number": l.number,
                "time_s": data::round_to(l.time_s, 3),
                "avg_kmh": data::round_to(avg * 3.6, 0),
                "flags": flags(&l.flags),
                "role": role.unwrap_or(if is_hot { "lap" } else { "other" }),
                "line": line(&resample(&l.pos, 1.0)),
            }));
        }
        // the same place in several laps: rather the edge than the driver
        let need = 2.max(hot / 2);
        for g in group(&beyond, layout.spacing_m) {
            if g.laps.len() >= need {
                spots.push(Spot {
                    kind: "beyond",
                    at: g.at,
                    along_m: along(g.i),
                    text: format!(
                        "{} of {hot} laps beyond the edge, the car's centre up to {:.1} m{}",
                        g.laps.len(),
                        g.max,
                        // on a kerb: the drivers, not the edge
                        if kerbs.iter().any(|&k| dist(k, g.at) < 15.0) {
                            ", with wheels on a curb there"
                        } else {
                            ""
                        }
                    ),
                });
            }
        }
        for g in group(&inside_kerb, layout.spacing_m) {
            if g.laps.len() >= 2 {
                spots.push(Spot {
                    kind: "kerb",
                    at: g.at,
                    along_m: along(g.i),
                    text: format!(
                        "curb up to {:.1} m inside the edge in {} laps",
                        g.max,
                        g.laps.len()
                    ),
                });
            }
        }

        // LMU's own edge
        let mut far: Vec<Hit> = Vec::new();
        let mut all_game: Vec<Hit> = Vec::new();
        let mut game_laps: Vec<usize> = Vec::new();
        for e in &r.game_edges {
            let a = li.nearest(e.point, 10.0);
            let b = ri.nearest(e.point, 10.0);
            let d = match (&a, &b) {
                (Some(a), Some(b)) => a.dist.min(b.dist),
                (Some(a), None) => a.dist,
                (None, Some(b)) => b.dist,
                (None, None) => continue,
            };
            game_edges_json.push(round2(e.point));
            if !game_laps.contains(&e.lap) {
                game_laps.push(e.lap);
            }
            if let Some(i) = li.nearest(e.point, 80.0).map(|n| n.seg) {
                all_game.push(Hit {
                    i,
                    value: d,
                    lap: e.lap,
                    at: e.point,
                });
            }
            if d > 0.5
                && let Some(i) = li.nearest(e.point, 80.0).map(|n| n.seg)
            {
                far.push(Hit {
                    i,
                    value: d,
                    lap: e.lap,
                    at: e.point,
                });
            }
        }
        // a place where the game's edge is off in most laps, by more than
        // the scatter of single points: the median of all its points within
        // 15 m along the track
        let need = 2.max(game_laps.len() / 2);
        for g in group(&far, layout.spacing_m) {
            let near: Vec<f64> = all_game
                .iter()
                .filter(|h| (h.i as f64 - g.i as f64).abs() * layout.spacing_m < 15.0)
                .map(|h| h.value)
                .collect();
            let typical = (near.len() > 3).then(|| percentile(&near, 50.0));
            if g.laps.len() >= need && typical.is_some_and(|m| m > 0.5) {
                spots.push(Spot {
                    kind: "game",
                    at: g.at,
                    along_m: along(g.i),
                    text: format!(
                        "the game's edge up to {:.1} m away ({} laps)",
                        g.max,
                        g.laps.len()
                    ),
                });
            }
        }
    }

    spots.sort_by(|a, b| a.along_m.total_cmp(&b.along_m));

    // the turns in this game's coordinates, numbered from its start line
    // (a full lap's first point; without recordings the layout's)
    let start = r
        .zip(track)
        .and_then(|(r, (k, _))| {
            r.laps
                .iter()
                .find(|l| !l.flags.out_lap && r.sessions[l.session].track_key == k)
                .and_then(|l| l.pos.first().copied())
        })
        .unwrap_or(left[0]);
    let start_i = li.nearest(start, 80.0).map_or(0, |m| m.seg);
    let point = |v: &Value| -> Option<P> { Some(to_game.apply([v[0].as_f64()?, v[1].as_f64()?])) };
    let mut turns: Vec<(usize, Value)> = layout
        .turns
        .iter()
        .filter_map(|t| {
            let apex = point(&t["apex"])?;
            let sector = point(&t["sector_start"])?;
            let at = li.nearest(apex, 80.0)?.seg;
            // the sector start as a line across the track
            let a = li.nearest(sector, 80.0)?.point;
            let b = ri.nearest(sector, 80.0)?.point;
            Some((
                (at + left.len() - start_i) % left.len(),
                json!({
                    "id": t["id"],
                    "name": t["name"],
                    "direction": t["direction"],
                    "min_radius_m": t["min_radius_m"],
                    "apex": round2(apex),
                    "start": point(&t["start"]).map(round2),
                    "end": point(&t["end"]).map(round2),
                    "sector_line": [round2(a), round2(b)],
                }),
            ))
        })
        .collect();
    turns.sort_by_key(|t| t.0);
    let turns: Vec<Value> = turns
        .into_iter()
        .enumerate()
        .map(|(k, (_, mut t))| {
            t["number"] = json!(k + 1);
            t
        })
        .collect();

    let width: Vec<f64> = left
        .iter()
        .filter_map(|&p| ri.nearest(p, 60.0).map(|n| n.dist))
        .collect();
    json!({
        "layout": {
            "id": layout.id,
            "name": layout.name,
            "source": layout.source,
            "width_median_m": data::round_to(percentile(&width, 50.0), 2),
        },
        "track": track.map(|(k, e)| json!({
            "track_key": k,
            "track_name": r.and_then(|r| r.sessions.iter().find(|s| s.track_key == k)).map(|s| s.track_name.clone()),
            "game": r.and_then(|r| r.sessions.iter().find(|s| s.track_key == k)).map(|s| s.game.as_str()),
            "rotation_deg": e["rotation_deg"],
            "shift_m": e["shift_m"],
            "fit": e["fit"],
        })),
        "half_width_m": half,
        "left": line(&left),
        "right": line(&right),
        "laps": laps_json,
        "contacts": contacts_json,
        "game_edges": game_edges_json,
        "turns": turns,
        "spots": spots.iter().map(|s| json!({
            "kind": s.kind,
            "at": round2(s.at),
            "along_m": data::round_to(s.along_m, 0),
            "text": s.text,
        })).collect::<Vec<_>>(),
    })
}

/// Answers GET / (the page) and GET /data.json until stopped.
fn serve(port: u16, data: &str) -> Result<(), String> {
    let listener =
        TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    println!("open http://{addr}/ (Ctrl+C to stop)");
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let mut reader = BufReader::new(&stream);
        let mut request = String::new();
        if reader.read_line(&mut request).is_err() {
            continue;
        }
        // the rest of the header
        let mut header = String::new();
        while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
            header.clear();
        }
        let path = request.split_whitespace().nth(1).unwrap_or("/");
        let (status, kind, body) = match path {
            "/" => ("200 OK", "text/html; charset=utf-8", PAGE),
            "/data.json" => ("200 OK", "application/json", data),
            _ => ("404 Not Found", "text/plain", "not found"),
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
             Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }
    Ok(())
}

pub fn view(args: &[String]) -> Result<(), String> {
    let id: String = required(args, "--layout")?;
    data::check_id(&id)?;
    let dir = crate::data_dir(args)?;
    let layout = data::read_layout(&dir, &id)?;
    let half: f64 = arg(args, "--half-width")?.unwrap_or(1.0);
    let port: u16 = arg(args, "--port")?.unwrap_or(8642);
    let files = files_of(args);
    let games = data::read_games(&dir)?;

    let r = if files.is_empty() {
        None
    } else {
        Some(load(files)?)
    };
    // the recordings' track that uses this layout
    let track = match &r {
        None => None,
        Some(r) => {
            let keys: Vec<&str> = r.sessions.iter().map(|s| s.track_key.as_str()).collect();
            let found = keys
                .iter()
                .find(|k| games.get(**k).is_some_and(|e| e["layout"] == id.as_str()));
            match found {
                Some(k) => Some(*k),
                None => {
                    return Err(format!(
                        "no track in the recordings uses layout {id} ({}); run `align` for it first",
                        keys.join(", ")
                    ));
                }
            }
        }
    };
    let entry = track.and_then(|k| games.get(k).map(|e| (k, e)));
    let data = collect(&layout, r.as_ref(), entry, half);
    if let Some(spots) = data["spots"].as_array() {
        println!("{} places to look at", spots.len());
        for s in spots {
            println!(
                "  {:>5} m  {}",
                s["along_m"].as_f64().unwrap_or(0.0),
                s["text"].as_str().unwrap_or("")
            );
        }
    }
    serve(port, &data.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(i: usize, value: f64, lap: usize) -> Hit {
        Hit {
            i,
            value,
            lap,
            at: [i as f64, value],
        }
    }

    #[test]
    fn groups_neighbouring_places() {
        // 1 m spacing: 10 m and 30 m are neighbouring 25 m bins, 200 m not
        let g = group(
            &[
                hit(10, 0.5, 1),
                hit(30, 1.2, 2),
                hit(31, 0.7, 1),
                hit(200, 0.9, 3),
            ],
            1.0,
        );
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].laps, vec![1, 2]);
        assert_eq!((g[0].max, g[0].i, g[0].at), (1.2, 30, [30.0, 1.2]));
        assert_eq!(g[1].laps, vec![3]);
    }
}
