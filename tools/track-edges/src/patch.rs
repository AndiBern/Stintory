// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `patch`: a variant of a layout that differs on one stretch (a chicane
//! left out, another hairpin): a copy of the layout with that stretch of
//! each edge replaced by an edge driven there. Only the stretch has to be
//! driven, with some meters on the layout's lines before and after it.

use serde_json::{Value, json};

use crate::data::{self, Layout};
use crate::geom::{Index, P, length, resample};
use crate::turns::Centre;
use crate::{
    check_sides, checks, data_dir, edge_from, files_of, header, lap, load, required, source_info,
    write_svg,
};

/// A driven point this close to the layout's edge is on it, meters.
const ON_M: f64 = 0.5;
/// The replaced stretch leaves the layout's edge by more than this, meters.
const AWAY_M: f64 = 3.0;
/// The driven line has to be on the layout's edge for this long before and
/// after the replaced stretch (not just touching it), meters.
const MIN_ON_M: usize = 30;
/// A turn whose apex is farther than this from the new center line isn't
/// on the variant, meters.
const ON_TRACK_M: f64 = 3.0;

/// What was replaced on one edge.
struct Splice {
    /// meters of the layout's edge replaced, meters driven instead
    replaced_m: f64,
    driven_m: f64,
    /// farthest the driven edge goes from the layout's edge, meters
    max_away_m: f64,
}

/// The layout's edge with the stretch where the driven edge leaves it
/// replaced by the driven edge.
fn splice(base: &[P], driven: &[P], side: &str) -> Result<(Vec<P>, Splice), String> {
    let bi = Index::new(base);
    let near: Vec<Option<(f64, usize)>> = driven
        .iter()
        .map(|&p| bi.nearest(p, 100.0).map(|n| (n.dist, n.seg)))
        .collect();
    let on = |k: usize| near[k].is_some_and(|(d, _)| d <= ON_M);
    let n = near.len();
    // stretches off the layout's edge, with enough driven on it before and
    // after: (last point on it before, first point on it after, farthest)
    let mut runs = Vec::new();
    let mut k = 0;
    while k < n {
        if on(k) {
            k += 1;
            continue;
        }
        let a = k;
        while k < n && !on(k) {
            k += 1;
        }
        let b = k;
        let away = (a..b)
            .map(|j| near[j].map_or(f64::INFINITY, |(d, _)| d))
            .fold(0.0, f64::max);
        let before = (0..a).rev().take_while(|&j| on(j)).count();
        let after = (b..n).take_while(|&j| on(j)).count();
        if away > AWAY_M && before >= MIN_ON_M && after >= MIN_ON_M {
            runs.push((a - 1, b, away));
        }
    }
    let (a, b, away) = match runs.as_slice() {
        [one] => *one,
        [] => {
            return Err(format!(
                "the {side} line doesn't leave the layout's {side} edge by more than {AWAY_M} m \
                 with {MIN_ON_M} m on it before and after"
            ));
        }
        more => {
            return Err(format!(
                "the {side} line leaves the layout's {side} edge in {} places; drive only the \
                 stretch that differs (with some meters on the line before and after)",
                more.len()
            ));
        }
    };
    let (Some((_, ia)), Some((_, sb))) = (near[a], near[b]) else {
        unreachable!("on points have a nearest point");
    };
    let ib = sb + 1;
    if ia >= ib {
        return Err(format!(
            "the replaced stretch of the {side} edge crosses the layout's start line"
        ));
    }
    let mut out: Vec<P> = base[..=ia].to_vec();
    out.extend_from_slice(&driven[a + 1..b]);
    out.extend_from_slice(&base[ib..]);
    Ok((
        out,
        Splice {
            replaced_m: length(&base[ia..=ib]),
            driven_m: length(&driven[a..=b]),
            max_away_m: away,
        },
    ))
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

    let left_d = edge_from(ll, 1.0, half, 1.0);
    let right_d = edge_from(rl, -1.0, half, 1.0);
    let (left, ls) = splice(&base.left, &left_d, "left")?;
    let (right, rs) = splice(&base.right, &right_d, "right")?;
    let left = resample(&left, base.spacing_m);
    let right = resample(&right, base.spacing_m);

    let mut report = vec![header(session)];
    report.push(format!("base layout: {from} · {}", base.name));
    for (side, s) in [("left", &ls), ("right", &rs)] {
        report.push(format!(
            "{side} edge: {:.0} m of {from} replaced by {:.0} m driven (up to {:.1} m away from it)",
            s.replaced_m, s.driven_m, s.max_away_m
        ));
    }
    report.push(format!(
        "edges: left {:.0} m, right {:.0} m (base: {:.0} m, {:.0} m)",
        length(&left),
        length(&right),
        length(&base.left),
        length(&base.right)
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
        &format!("{from} with a stretch of each edge driven"),
        half,
        Some(ll),
        Some(rl),
    );
    source["base_layout"] = json!(from);
    source["replaced_m"] = json!({
        "left": data::round_to(ls.replaced_m, 0),
        "right": data::round_to(rs.replaced_m, 0),
    });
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
        &layout.left,
        &layout.right,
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
        let (edge, s) = splice(&straight(), &driven, "left").unwrap();
        assert!(edge.iter().any(|p| p[1] == 10.0));
        assert!(edge.first() == Some(&[0.0, 0.0]) && edge.last() == Some(&[400.0, 0.0]));
        assert!((s.max_away_m - 10.0).abs() < 1e-9);
        assert!(
            s.replaced_m > 40.0 && s.replaced_m < 50.0,
            "{}",
            s.replaced_m
        );
    }

    #[test]
    fn needs_the_line_before_and_after() {
        // starts away from the edge (out of the pits): no join before it
        let driven: Vec<P> = (100..=300)
            .map(|i| [f64::from(i), if i < 150 { 10.0 } else { 0.0 }])
            .collect();
        assert!(splice(&straight(), &driven, "left").is_err());
    }
}
