// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `view`: a page on 127.0.0.1 with a layout, the laps of some recordings,
//! where wheels went off the tarmac, the game's own edge (LMU) and places
//! that look wrong. The turns can be edited there and saved into the layout
//! file. A background image can be loaded in the page for reference; it
//! stays in the browser.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

use serde_json::{Value, json};

use crate::align::Rigid;
use crate::data::{self, Layout};
use crate::geom::{Index, P, dist, left_normal, percentile, resample, tangents};
use crate::turns::{
    Bend, Centre, TurnDef, earliest_braking, sector_starts, share_overlaps, to_game,
};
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
        |(_, e)| to_game(e),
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

    // the centre line in this game's coordinates, the turns on it (indices
    // = metres along it) and where this game's lap starts on it (a full
    // lap's first point; without recordings the layout's start)
    let c = Centre::new(layout);
    let centre: Vec<P> = c.points.iter().map(|&p| to_game.apply(p)).collect();
    let mut closed = centre.clone();
    closed.push(centre[0]);
    let gi = Index::new(&closed);
    let lap_start = r
        .zip(track)
        .and_then(|(r, (k, _))| {
            r.laps
                .iter()
                .find(|l| !l.flags.out_lap && r.sessions[l.session].track_key == k)
                .and_then(|l| l.pos.first().copied())
        })
        .unwrap_or(centre[0]);
    let start_index = gi.nearest(lap_start, 80.0).map_or(0, |m| m.seg % c.len());
    let centre_width: Vec<f64> = centre
        .iter()
        .map(|&p| match (li.nearest(p, 40.0), ri.nearest(p, 40.0)) {
            (Some(a), Some(b)) => data::round_to(dist(a.point, b.point), 1),
            _ => 12.0,
        })
        .collect();
    let ix = c.index();
    let removed: Vec<usize> = layout
        .turns_removed
        .iter()
        .filter_map(|&p| c.at(&ix, p))
        .collect();
    let turns: Vec<Value> = TurnDef::read(layout, &c)
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "direction": if t.bend.left_hand { "left" } else { "right" },
                "start": t.bend.start,
                "apex": t.bend.apex,
                "end": t.bend.end,
                "sector": t.sector,
                "manual": t.manual,
                "sector_manual": t.sector_manual,
                "min_radius_m": if t.bend.min_radius_m.is_finite() {
                    json!(data::round_to(t.bend.min_radius_m, 0))
                } else {
                    json!(null)
                },
            })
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
        "centre": line(&centre),
        "curvature": c.k.iter().map(|&k| data::round_to(k, 6)).collect::<Vec<_>>(),
        "centre_width": centre_width,
        "start_index": start_index,
        "turns": turns,
        "turns_removed": removed,
        "spots": spots.iter().map(|s| json!({
            "kind": s.kind,
            "at": round2(s.at),
            "along_m": data::round_to(s.along_m, 0),
            "text": s.text,
        })).collect::<Vec<_>>(),
    })
}

/// Saves the turns sent by the page (indices on the centre line) into the
/// layout file. New and moved turns get their extent from the bend, and
/// their sector start from the braking in the viewer's recordings.
fn save(
    layout: &mut Layout,
    dir: &std::path::Path,
    body: &str,
    r: Option<&Recording>,
    track: Option<(&str, &Value)>,
) -> Result<(), String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("bad request: {e}"))?;
    let c = Centre::new(layout);
    let n = c.len();
    let index = |x: &Value| -> Result<Option<usize>, String> {
        if x.is_null() {
            return Ok(None);
        }
        x.as_u64()
            .map(|i| i as usize)
            .filter(|&i| i < n)
            .map(Some)
            .ok_or_else(|| format!("bad position {x}"))
    };
    let mut defs: Vec<(TurnDef, bool)> = Vec::new();
    for t in v["turns"].as_array().ok_or("no turns")? {
        let id = t["id"].as_str().unwrap_or("").to_string();
        data::check_id(&id).map_err(|_| {
            format!("turn id {id:?}: use lower-case letters, digits and dashes (e.g. copse)")
        })?;
        if defs.iter().any(|(d, _)| d.id == id) {
            return Err(format!("the id {id} is used twice"));
        }
        let apex = index(&t["apex"])?.ok_or("a turn without an apex")?;
        let (start, end) = (index(&t["start"])?, index(&t["end"])?);
        let left_hand = match t["direction"].as_str() {
            Some("left") => true,
            Some("right") => false,
            _ => c.k[apex] > 0.0,
        };
        defs.push((
            TurnDef {
                id,
                name: t["name"].as_str().unwrap_or("").trim().to_string(),
                bend: Bend {
                    left_hand,
                    start: start.unwrap_or(apex),
                    apex,
                    end: end.unwrap_or(apex),
                    min_radius_m: 0.0,
                },
                manual: t["manual"].as_bool().unwrap_or(false),
                sector: index(&t["sector"])?,
                sector_manual: t["sector_manual"].as_bool().unwrap_or(false),
            },
            start.is_none() || end.is_none(),
        ));
    }
    defs.sort_by_key(|(d, _)| d.bend.apex);
    // the extent of new and moved turns, up to their neighbours
    let m = defs.len();
    for i in 0..m {
        if defs[i].1 {
            let prev = (m > 1).then(|| defs[(i + m - 1) % m].0.bend.apex);
            let next = (m > 1).then(|| defs[(i + 1) % m].0.bend.apex);
            let (s, e) = c.extent(defs[i].0.bend.apex, prev, next);
            defs[i].0.bend.start = s;
            defs[i].0.bend.end = e;
        }
    }
    let mut turns: Vec<TurnDef> = defs.into_iter().map(|(d, _)| d).collect();
    share_overlaps(&mut turns, &c);
    for t in &mut turns {
        t.bend.min_radius_m = c.min_radius(t.bend.start, t.bend.end);
    }
    let earliest = match (r, track) {
        (Some(r), Some((key, entry))) => {
            let t = to_game(entry).inverse();
            earliest_braking(&turns, &c, &[r], &|k: &str| (k == key).then_some(t)).0
        }
        _ => vec![None; turns.len()],
    };
    let sectors = sector_starts(&turns, &earliest, n, false);
    layout.turns = turns
        .iter()
        .zip(&sectors)
        .map(|(t, (s, _))| t.to_json(&c, *s))
        .collect();
    // deleted detected turns: `turns` doesn't add them again
    for x in v["removed"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if let Some(i) = index(x)? {
            let p = c.points[i];
            if !layout.turns_removed.iter().any(|&q| dist(q, p) < 30.0) {
                layout.turns_removed.push(p);
            }
        }
    }
    data::write_layout(dir, layout)?;
    Ok(())
}

/// A request: method, path, the headers needed and the body.
struct Request {
    method: String,
    path: String,
    host: String,
    origin: Option<String>,
    json: bool,
    body: String,
}

fn read_request(stream: &std::net::TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let (mut host, mut origin, mut json, mut length) = (String::new(), None, false, 0usize);
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).ok()? <= 2 {
            break;
        }
        let Some((k, v)) = h.split_once(':') else {
            continue;
        };
        let v = v.trim().to_string();
        match k.trim().to_ascii_lowercase().as_str() {
            "host" => host = v,
            "origin" => origin = Some(v),
            "content-type" => json = v.starts_with("application/json"),
            "content-length" => length = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    if length > 16 << 20 {
        return None;
    }
    let mut body = vec![0; length];
    std::io::Read::read_exact(&mut reader, &mut body).ok()?;
    Some(Request {
        method,
        path,
        host,
        origin,
        json,
        body: String::from_utf8(body).ok()?,
    })
}

/// Serves the page until stopped: GET / and /data.json, POST /turns. Only
/// for this computer: the Host must be this address, and a POST must be
/// JSON (other web pages can't send that without asking) from this page.
fn serve(
    port: u16,
    mut handle: impl FnMut(&str, &str, &str) -> (&'static str, &'static str, String),
) -> Result<(), String> {
    let listener =
        TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let hosts = [addr.to_string(), format!("localhost:{}", addr.port())];
    println!("open http://{addr}/ (Ctrl+C to stop)");
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let Some(req) = read_request(&stream) else {
            continue;
        };
        let own_origin = req
            .origin
            .as_deref()
            .is_none_or(|o| hosts.iter().any(|h| o == format!("http://{h}")));
        let (status, kind, body) = if !hosts.contains(&req.host) {
            ("403 Forbidden", "text/plain", "wrong host".to_string())
        } else if req.method == "POST" && !(req.json && own_origin) {
            (
                "403 Forbidden",
                "text/plain",
                "not from this page".to_string(),
            )
        } else {
            handle(&req.method, &req.path, &req.body)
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

fn print_spots(data: &Value) {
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
}

pub fn view(args: &[String]) -> Result<(), String> {
    let id: String = required(args, "--layout")?;
    data::check_id(&id)?;
    let dir = crate::data_dir(args)?;
    let mut layout = data::read_layout(&dir, &id)?;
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
    print_spots(&data);
    let mut data = data.to_string();
    serve(port, |method, path, body| match (method, path) {
        ("GET", "/") => ("200 OK", "text/html; charset=utf-8", PAGE.to_string()),
        ("GET", "/data.json") => ("200 OK", "application/json", data.clone()),
        ("POST", "/turns") => match save(&mut layout, &dir, body, r.as_ref(), entry) {
            Ok(()) => {
                println!("saved the turns of {id}");
                data = collect(&layout, r.as_ref(), entry, half).to_string();
                ("200 OK", "application/json", data.clone())
            }
            Err(e) => ("400 Bad Request", "text/plain; charset=utf-8", e),
        },
        _ => ("404 Not Found", "text/plain", "not found".to_string()),
    })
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
