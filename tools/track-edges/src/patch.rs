// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `patch`: a variant of a layout that differs on some stretches (a chicane
//! left out, another hairpin): a copy of the layout with those stretches of
//! each edge replaced by an edge driven there. Only the stretches have to be
//! driven, with some meters on the layout's lines before and after each.

use serde_json::{Value, json};

use crate::data::{self, Layout};
use crate::geom::{Index, P, length};
use crate::turns::Centre;
use crate::{
    check_sides, checks, data_dir, edge_from, files_of, header, lap, load, required, reversal_note,
    source_info, svg, write_svg,
};

/// A driven point this close to the layout's edge is on it, meters.
const ON_M: f64 = 0.5;
/// The replaced stretch leaves the layout's edge by more than this, meters.
const AWAY_M: f64 = 3.0;
/// The driven line has to be on the layout's edge for this long before and
/// after the replaced stretch (not just touching it), meters.
const MIN_ON_M: usize = 30;
/// The joins go where the driven edge is this close to the layout's edge,
/// meters …
const JOIN_M: f64 = 0.1;
/// … at least this far from the replaced stretch (where the layout's edge
/// may already bend off), meters
const JOIN_GAP_M: usize = 5;
/// Each join blends from one edge into the other over this length, meters.
const BLEND_M: usize = 10;
/// A turn whose apex is farther than this from the new center line isn't
/// on the variant, meters.
const ON_TRACK_M: f64 = 3.0;

/// A stretch where the driven edge leaves the layout's edge by more than
/// [`AWAY_M`], with [`MIN_ON_M`] on it before and after.
struct Place {
    /// driven points: the first off the layout's edge, the first on it again
    a: usize,
    b: usize,
    /// driven points on the layout's edge before and after
    before: usize,
    after: usize,
    /// farthest the driven edge goes from the layout's edge, meters
    away_m: f64,
    /// meters along the layout's edge from its start line to the place
    at_m: f64,
}

/// What was replaced at one place.
struct Splice {
    /// meters of the layout's edge replaced, meters driven instead
    replaced_m: f64,
    driven_m: f64,
}

/// Smooth 0 → 1 for t from 0 to 1.
fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A driven edge against the layout's edge on the same side.
struct Edge<'a> {
    side: &'a str,
    base: &'a [P],
    driven: &'a [P],
    /// per driven point: distance to the layout's edge, its segment there
    /// and the nearest point on it
    near: Vec<Option<(f64, usize, P)>>,
    spacing: f64,
}

impl<'a> Edge<'a> {
    fn new(side: &'a str, base: &'a [P], driven: &'a [P], spacing: f64) -> Self {
        let bi = Index::new(base);
        let near = driven
            .iter()
            .map(|&p| bi.nearest(p, 100.0).map(|n| (n.dist, n.seg, n.point)))
            .collect();
        Self {
            side,
            base,
            driven,
            near,
            spacing,
        }
    }

    /// A length in points (the edges have a point every `spacing` meters).
    fn pts(&self, m: usize) -> usize {
        ((m as f64 / self.spacing).round() as usize).max(1)
    }

    fn d(&self, k: usize) -> f64 {
        self.near[k].map_or(f64::INFINITY, |(d, _, _)| d)
    }

    fn on(&self, k: usize) -> bool {
        self.d(k) <= ON_M
    }

    fn seg(&self, k: usize) -> usize {
        self.near[k].expect("on the edge").1
    }

    /// The places where the driven edge leaves the layout's edge, in the
    /// order of the layout from its start line.
    fn places(&self) -> Vec<Place> {
        let min_on = self.pts(MIN_ON_M);
        let n = self.near.len();
        let mut places = Vec::new();
        let mut k = 0;
        while k < n {
            if self.on(k) {
                k += 1;
                continue;
            }
            let a = k;
            while k < n && !self.on(k) {
                k += 1;
            }
            let b = k;
            let away_m = (a..b).map(|j| self.d(j)).fold(0.0, f64::max);
            let before = (0..a).rev().take_while(|&j| self.on(j)).count();
            let after = (b..n).take_while(|&j| self.on(j)).count();
            if away_m > AWAY_M && before >= min_on && after >= min_on {
                places.push(Place {
                    a,
                    b,
                    before,
                    after,
                    away_m,
                    at_m: length(&self.base[..=self.seg(a - 1)]),
                });
            }
        }
        places.sort_by(|x, y| x.at_m.total_cmp(&y.at_m));
        places
    }

    /// The driven stretch of a place, for the plot.
    fn stretch(&self, p: &Place) -> Vec<P> {
        self.driven[p.a - 1..=p.b].to_vec()
    }

    /// The layout's edge with the given places replaced by the driven edge.
    /// The joins go where the two agree best near each place (not right
    /// where the layout's edge bends off), and blend from one into the
    /// other over [`BLEND_M`], so small offsets leave no step. `places` are
    /// (number, place) in the layout's order.
    fn splice(&self, places: &[(usize, &Place)]) -> Result<(Vec<P>, Vec<Splice>), String> {
        let (join_gap, blend_n) = (self.pts(JOIN_GAP_M), self.pts(BLEND_M));
        let (base, driven, side) = (self.base, self.driven, self.side);
        // the joins: the first point (going away from the place, past the
        // gap) where the edges agree within JOIN_M, else where they agree
        // best; with room for the blend
        let pick = |range: Vec<usize>| -> usize {
            range
                .iter()
                .copied()
                .find(|&k| self.d(k) <= JOIN_M)
                .or_else(|| {
                    range
                        .iter()
                        .copied()
                        .min_by(|&x, &y| self.d(x).total_cmp(&self.d(y)))
                })
                .expect("enough points on the edge")
        };
        let point = |k: usize| self.near[k].expect("on the edge").2;
        let blend = |k: usize, w: f64| -> P {
            let (q, p) = (point(k), driven[k]);
            [q[0] + w * (p[0] - q[0]), q[1] + w * (p[1] - q[1])]
        };
        // per place: the driven points joined at, and the layout's points
        // replaced from ia to ib
        let mut joins = Vec::new();
        for &(no, p) in places {
            let ja = pick((p.a - p.before + blend_n..p.a - join_gap).rev().collect());
            let jb = pick((p.b + join_gap..p.b + p.after - blend_n).collect());
            let (ia, ib) = (self.seg(ja + 1 - blend_n), self.seg(jb + blend_n - 1) + 1);
            if ia >= ib {
                return Err(format!(
                    "place {no} on the {side} edge crosses the layout's start line"
                ));
            }
            joins.push((no, ja, jb, ia, ib));
        }
        for w in joins.windows(2) {
            let ((n1, .., ib1), (n2, _, _, ia2, _)) = (w[0], w[1]);
            if ib1 > ia2 {
                return Err(format!(
                    "places {n1} and {n2} on the {side} edge are too close together to patch both"
                ));
            }
        }
        let mut out: Vec<P> = Vec::new();
        let mut splices = Vec::new();
        let mut from = 0;
        for &(_, ja, jb, ia, ib) in &joins {
            out.extend_from_slice(&base[from..=ia]);
            // into the driven edge …
            for (j, k) in (ja + 1 - blend_n..=ja).enumerate() {
                out.push(blend(k, smoothstep((j + 1) as f64 / blend_n as f64)));
            }
            out.extend_from_slice(&driven[ja + 1..jb]);
            // … and back onto the layout's
            for (j, k) in (jb..jb + blend_n).enumerate() {
                out.push(blend(k, smoothstep(1.0 - j as f64 / blend_n as f64)));
            }
            splices.push(Splice {
                replaced_m: length(&base[ia..=ib]),
                driven_m: length(&driven[ja + 1 - blend_n..jb + blend_n]),
            });
            from = ib;
        }
        out.extend_from_slice(&base[from..]);
        Ok((out, splices))
    }
}

/// A list of place numbers like `1,2,4`.
fn place_list(args: &[String], name: &str) -> Result<Option<Vec<usize>>, String> {
    let Some(v) = crate::arg::<String>(args, name)? else {
        return Ok(None);
    };
    let mut out = Vec::new();
    for part in v.split(',') {
        let n: usize = part
            .trim()
            .parse()
            .ok()
            .filter(|&n| n >= 1)
            .ok_or_else(|| format!("{name}: {part:?} isn't a place number (1, 2, …)"))?;
        if out.contains(&n) {
            return Err(format!("{name}: place {n} is given twice"));
        }
        out.push(n);
    }
    out.sort_unstable();
    Ok(Some(out))
}

/// One line per edge: where it leaves the layout's edge.
fn place_line(side: &str, places: &[Place]) -> String {
    let list: Vec<String> = places
        .iter()
        .enumerate()
        .map(|(i, p)| {
            format!(
                "{} at {:.0} m (up to {:.1} m away)",
                i + 1,
                p.at_m,
                p.away_m
            )
        })
        .collect();
    match places.len() {
        0 => format!("{side} edge: no place to patch"),
        1 => format!("{side} edge: 1 place: {}", list[0]),
        n => format!("{side} edge: {n} places: {}", list.join(", ")),
    }
}

/// The numbers of the places to patch on one edge (1-based), or why none
/// can be chosen.
fn chosen(
    side: &str,
    places: &[Place],
    wanted: Option<&[usize]>,
    option: &str,
) -> Result<Vec<usize>, String> {
    match (places.len(), wanted) {
        (0, _) => Err(format!(
            "the {side} line doesn't leave the layout's {side} edge by more than {AWAY_M} m \
             with {MIN_ON_M} m on it before and after"
        )),
        (n, Some(w)) => match w.iter().find(|&&k| k > n) {
            Some(k) => Err(format!(
                "{option}: there is no place {k} on the {side} edge (it has {n})"
            )),
            None => Ok(w.to_vec()),
        },
        (1, None) => Ok(vec![1]),
        (n, None) => Err(format!(
            "the {side} line leaves the layout's {side} edge in {n} places: choose the ones to \
             patch with --places (e.g. --places 1,2), or per edge with --left-places and \
             --right-places (--svg marks them)"
        )),
    }
}

/// The marks for the plot: one per place number, or one per edge where the
/// edges' places with that number are apart.
fn marks(edges: [(&Edge, &[Place], &[usize]); 2]) -> Vec<svg::Mark> {
    let centre = |s: &[P]| -> P {
        let n = s.len().max(1) as f64;
        let (x, y) = s.iter().fold((0.0, 0.0), |a, p| (a.0 + p[0], a.1 + p[1]));
        [x / n, y / n]
    };
    let most = edges.iter().map(|e| e.1.len()).max().unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..most {
        let colour = svg::MARK_COLOURS[i % svg::MARK_COLOURS.len()];
        let mut parts: Vec<(&str, Vec<P>, bool)> = Vec::new();
        for (edge, places, chosen) in &edges {
            if let Some(p) = places.get(i) {
                parts.push((edge.side, edge.stretch(p), chosen.contains(&(i + 1))));
            }
        }
        let together = match parts.as_slice() {
            [a, b] => crate::geom::dist(centre(&a.1), centre(&b.1)) < 60.0,
            _ => false,
        };
        if together {
            out.push(svg::Mark {
                label: (i + 1).to_string(),
                colour,
                stretches: parts.into_iter().map(|(_, s, u)| (s, u)).collect(),
            });
        } else {
            for (side, s, u) in parts {
                out.push(svg::Mark {
                    label: format!("{side} {}", i + 1),
                    colour,
                    stretches: vec![(s, u)],
                });
            }
        }
    }
    out
}

pub fn patch(args: &[String]) -> Result<(), String> {
    let from: String = required(args, "--from")?;
    let id: String = required(args, "--layout")?;
    data::check_id(&from)?;
    data::check_id(&id)?;
    if from == id {
        return Err("--layout must be a new layout, not the one in --from".into());
    }
    let left_i: usize = required(args, "--left")?;
    let right_i: usize = required(args, "--right")?;
    let half: f64 = required(args, "--half-width")?;
    let replace = args.iter().any(|a| a == "--replace");
    let dir = data_dir(args)?;
    if data::layout_path(&dir, &id).exists() && !replace {
        return Err(format!(
            "layout {id} exists already; add --replace to make it again"
        ));
    }
    let base = data::read_layout(&dir, &from)?;
    let r = load(files_of(args))?;
    let (ll, rl) = (lap(&r, left_i)?, lap(&r, right_i)?);
    let session = &r.sessions[ll.session];
    if r.sessions[rl.session].track_key != session.track_key {
        return Err("the two laps are on different tracks".into());
    }
    // the layout is in the coordinates of the game it was driven in
    let base_game = base.source["game"].as_str().unwrap_or("");
    if base_game != session.game.as_str() {
        return Err(format!(
            "{from} was driven in {base_game}, the recording is from {}: patch needs the same game",
            session.game.as_str()
        ));
    }
    check_sides(ll, rl, left_i, right_i)?;

    // at the layout's point spacing; the layout's points outside the
    // stretch stay as they are
    let (left_d, left_rev) = edge_from(ll, 1.0, half, base.spacing_m);
    let (right_d, right_rev) = edge_from(rl, -1.0, half, base.spacing_m);
    let le = Edge::new("left", &base.left, &left_d, base.spacing_m);
    let re = Edge::new("right", &base.right, &right_d, base.spacing_m);
    let (lp, rp) = (le.places(), re.places());
    let both = place_list(args, "--places")?;
    let left_want = place_list(args, "--left-places")?.or_else(|| both.clone());
    let right_want = place_list(args, "--right-places")?.or_else(|| both.clone());
    let option = |own: &str| if both.is_some() { "--places" } else { own }.to_string();
    let lc = chosen("left", &lp, left_want.as_deref(), &option("--left-places"));
    let rc = chosen(
        "right",
        &rp,
        right_want.as_deref(),
        &option("--right-places"),
    );

    let mut report = vec![header(session)];
    report.push(format!("base layout: {from} · {}", base.name));
    report.push(place_line("left", &lp));
    report.push(place_line("right", &rp));
    let edge_laps = [("left", left_i), ("right", right_i)];
    let (lc, rc) = match (lc, rc) {
        (Ok(lc), Ok(rc)) => (lc, rc),
        (lc, rc) => {
            // the places found, on the base layout, to choose from
            let none = Vec::new();
            let marks = marks([
                (&le, &lp, lc.as_ref().unwrap_or(&none)),
                (&re, &rp, rc.as_ref().unwrap_or(&none)),
            ]);
            for line in &report {
                println!("{line}");
            }
            write_svg(
                args,
                &r,
                &session.track_key,
                &edge_laps,
                [&base.left, &base.right],
                &marks,
                &report,
            )?;
            let errors: Vec<String> = [lc.err(), rc.err()].into_iter().flatten().collect();
            return Err(errors.join("\n"));
        }
    };
    // `chosen` checked the numbers
    let lsel: Vec<(usize, &Place)> = lc.iter().map(|&n| (n, &lp[n - 1])).collect();
    let rsel: Vec<(usize, &Place)> = rc.iter().map(|&n| (n, &rp[n - 1])).collect();
    let (left, ls) = le.splice(&lsel)?;
    let (right, rs) = re.splice(&rsel)?;
    for (side, sel, splices) in [("left", &lsel, &ls), ("right", &rsel, &rs)] {
        for ((no, p), s) in sel.iter().zip(splices.iter()) {
            report.push(format!(
                "{side} edge, place {no}: {:.0} m of {from} replaced by {:.0} m driven (up to {:.1} m away from it)",
                s.replaced_m, s.driven_m, p.away_m
            ));
        }
    }
    report.push(format!(
        "edges: left {:.0} m, right {:.0} m (base: {:.0} m, {:.0} m)",
        length(&left),
        length(&right),
        length(&base.left),
        length(&base.right)
    ));
    report.extend(reversal_note("left", &left_rev));
    report.extend(reversal_note("right", &right_rev));
    report.extend(checks(
        &r,
        &session.track_key,
        &edge_laps,
        half,
        &left,
        &right,
    ));

    // the turns of the base layout that are on the variant
    let mut layout = Layout {
        id: id.clone(),
        name: crate::arg(args, "--name")?.unwrap_or_else(|| session.track_name.clone()),
        spacing_m: base.spacing_m,
        source: Value::Null,
        left,
        right,
        turns: Vec::new(),
        turns_removed: Vec::new(),
    };
    let c = Centre::new(&layout);
    let mut closed = c.points.clone();
    closed.push(c.points[0]);
    let ci = Index::new(&closed);
    let on_track = |p: P| ci.nearest(p, 40.0).is_some_and(|m| m.dist <= ON_TRACK_M);
    let point = |v: &Value| -> Option<P> { Some([v[0].as_f64()?, v[1].as_f64()?]) };
    let mut dropped = Vec::new();
    for t in &base.turns {
        if point(&t["apex"]).is_some_and(on_track) {
            let mut t = t.clone();
            // a start, end or sector start in the replaced stretch: onto the
            // new center line
            for k in ["start", "end", "sector_start"] {
                if let Some(p) = point(&t[k])
                    && !on_track(p)
                    && let Some(m) = ci.nearest(p, 100.0)
                {
                    t[k] = json!([data::round_to(m.point[0], 2), data::round_to(m.point[1], 2)]);
                }
            }
            layout.turns.push(t);
        } else {
            dropped.push(format!(
                "{} {}",
                t["id"].as_str().unwrap_or("?"),
                t["name"].as_str().unwrap_or("")
            ));
        }
    }
    layout.turns_removed = base
        .turns_removed
        .iter()
        .copied()
        .filter(|&p| on_track(p))
        .collect();
    report.push(format!(
        "turns: {} of {} taken over{}",
        layout.turns.len(),
        base.turns.len(),
        if dropped.is_empty() {
            String::new()
        } else {
            format!("; not on this layout: {}", dropped.join(", "))
        }
    ));
    for line in &report {
        println!("{line}");
    }

    let mut source = source_info(
        &r,
        session,
        &format!("{from} with stretches of each edge driven"),
        half,
        Some(ll),
        Some(rl),
    );
    source["base_layout"] = json!(from);
    let total = |s: &[Splice]| data::round_to(s.iter().map(|s| s.replaced_m).sum(), 0);
    source["replaced_m"] = json!({ "left": total(&ls), "right": total(&rs) });
    source["places"] = json!({ "left": lc, "right": rc });
    layout.source = source.clone();
    println!("wrote {}", data::write_layout(&dir, &layout)?.display());

    let mut games = data::read_games(&dir)?;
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
    println!(
        "the turns' sector starts are {from}'s: run `turns` with recordings of {} to work them out for this layout",
        session.track_key
    );
    write_svg(
        args,
        &r,
        &session.track_key,
        &edge_laps,
        [&layout.left, &layout.right],
        &marks([(&le, &lp, &lc), (&re, &rp, &rc)]),
        &report,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A straight edge along x from 0 to 400 m, a point every meter.
    fn straight() -> Vec<P> {
        (0..=400).map(|i| [f64::from(i), 0.0]).collect()
    }

    /// The edge with its only place replaced.
    fn splice(base: &[P], driven: &[P]) -> Result<(Vec<P>, Splice, f64), String> {
        let e = Edge::new("left", base, driven, 1.0);
        let places = e.places();
        match places.as_slice() {
            [p] => {
                let (edge, mut s) = e.splice(&[(1, p)])?;
                Ok((edge, s.remove(0), p.away_m))
            }
            _ => Err(format!("{} places", places.len())),
        }
    }

    #[test]
    fn replaces_the_stretch_that_differs() {
        // driven from 100 to 300 m: on the edge, a 10 m bulge between 180
        // and 220 m, back on it
        let driven: Vec<P> = (100..=300)
            .map(|i| {
                let x = f64::from(i);
                let y = if (180..=220).contains(&i) { 10.0 } else { 0.0 };
                [x, y]
            })
            .collect();
        let (edge, s, away) = splice(&straight(), &driven).unwrap();
        assert!(edge.iter().any(|p| p[1] == 10.0));
        assert!(edge.first() == Some(&[0.0, 0.0]) && edge.last() == Some(&[400.0, 0.0]));
        assert!((away - 10.0).abs() < 1e-9);
        assert!(
            s.replaced_m > 60.0 && s.replaced_m < 80.0,
            "{}",
            s.replaced_m
        );
    }

    #[test]
    fn joins_without_steps() {
        // the driven line runs 0.3 m beside the layout's edge (on it, but
        // not exactly), and comes back from the bulge slowly
        let driven: Vec<P> = (100..=300)
            .map(|i| {
                let x = f64::from(i);
                let y = match i {
                    180..=220 => 10.0,
                    221..=236 => 0.3 + 0.15 * f64::from(236 - i) / 16.0 * 3.0,
                    _ => 0.3,
                };
                [x, y]
            })
            .collect();
        let (edge, ..) = splice(&straight(), &driven).unwrap();
        // no step anywhere except the bulge's own walls
        for w in edge.windows(2) {
            let outside = w[0][0] < 175.0 || w[1][0] > 240.0;
            if outside {
                assert!((w[1][1] - w[0][1]).abs() < 0.1, "{w:?}");
            }
        }
    }

    #[test]
    fn needs_the_line_before_and_after() {
        // starts away from the edge (out of the pits): no join before it
        let driven: Vec<P> = (100..=300)
            .map(|i| [f64::from(i), if i < 150 { 10.0 } else { 0.0 }])
            .collect();
        assert!(splice(&straight(), &driven).is_err());
    }

    /// Driven along the whole straight with bulges of `height` between the
    /// given meters.
    fn bulges(b: &[(i32, i32, f64)]) -> Vec<P> {
        (0..=400)
            .map(|i| {
                let y = b
                    .iter()
                    .find(|(from, to, _)| (*from..=*to).contains(&i))
                    .map_or(0.0, |b| b.2);
                [f64::from(i), y]
            })
            .collect()
    }

    #[test]
    fn finds_the_places_in_the_layouts_order() {
        let driven = bulges(&[(80, 100, 10.0), (180, 200, 6.0), (280, 300, 8.0)]);
        let base = straight();
        let e = Edge::new("left", &base, &driven, 1.0);
        let places = e.places();
        assert_eq!(places.len(), 3);
        for (p, at) in places.iter().zip([80.0, 180.0, 280.0]) {
            assert!((p.at_m - at).abs() <= 2.0, "{} {at}", p.at_m);
        }
        let away: Vec<f64> = places.iter().map(|p| p.away_m).collect();
        assert_eq!(away, [10.0, 6.0, 8.0]);
    }

    #[test]
    fn patches_only_the_chosen_places() {
        let base = straight();
        let driven = bulges(&[(80, 100, 10.0), (180, 200, 6.0), (280, 300, 8.0)]);
        let e = Edge::new("left", &base, &driven, 1.0);
        let places = e.places();
        let (edge, s) = e.splice(&[(1, &places[0]), (3, &places[2])]).unwrap();
        assert_eq!(s.len(), 2);
        let highest = |from: f64, to: f64| {
            edge.iter()
                .filter(|p| p[0] >= from && p[0] <= to)
                .map(|p| p[1])
                .fold(0.0, f64::max)
        };
        assert_eq!(highest(80.0, 100.0), 10.0);
        assert_eq!(highest(150.0, 230.0), 0.0);
        assert_eq!(highest(280.0, 300.0), 8.0);
        // in order along the edge, from end to end
        assert!(edge.windows(2).all(|w| w[1][0] >= w[0][0]));
        assert!(edge.first() == Some(&[0.0, 0.0]) && edge.last() == Some(&[400.0, 0.0]));
    }

    #[test]
    fn place_numbers() {
        let args = |v: &str| vec!["--places".to_string(), v.to_string()];
        assert_eq!(
            place_list(&args("4,1,2"), "--places").unwrap(),
            Some(vec![1, 2, 4])
        );
        assert!(place_list(&args("1,1"), "--places").is_err());
        assert!(place_list(&args("0"), "--places").is_err());
        assert!(place_list(&args("1,x"), "--places").is_err());
        assert_eq!(place_list(&[], "--places").unwrap(), None);
    }
}
