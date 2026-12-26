// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Check plot: the whole track in metres, to zoom into in a browser.

use std::fmt::Write;

use crate::geom::P;

fn path(out: &mut String, p: &[P], colour: &str, width: f64) {
    if p.is_empty() {
        return;
    }
    let _ = write!(
        out,
        r#"<path fill="none" stroke="{colour}" stroke-width="{width}" d="M"#
    );
    for q in p {
        let _ = write!(out, "{:.2} {:.2} ", q[0], q[1]);
    }
    out.push_str("\"/>\n");
}

/// A numbered place to point out (a stretch `patch` found): its stretches
/// of driven edge, drawn thick in its colour (dashed if not used), with a
/// ring and its label around them.
pub struct Mark {
    pub label: String,
    pub colour: &'static str,
    /// the stretches, each with whether it's used
    pub stretches: Vec<(Vec<P>, bool)>,
}

/// Colours for marks, none of them those of the edges, laps or game points.
pub const MARK_COLOURS: &[&str] = &[
    "#e08a00", "#8a3ffc", "#d12771", "#8d5524", "#0a9bc2", "#8f8f00",
];

/// The ring and label of a mark.
fn mark(out: &mut String, m: &Mark) {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in m.stretches.iter().flat_map(|s| &s.0) {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    if x0 > x1 {
        return;
    }
    for (stretch, used) in &m.stretches {
        let dash = if *used {
            ""
        } else {
            r#" stroke-dasharray="3 2""#
        };
        let _ = write!(
            out,
            r#"<path fill="none" stroke="{}" stroke-width="{}" stroke-opacity="0.8"{dash} d="M"#,
            m.colour,
            if *used { 1.2 } else { 0.8 }
        );
        for q in stretch {
            let _ = write!(out, "{:.2} {:.2} ", q[0], q[1]);
        }
        out.push_str("\"/>\n");
    }
    let used = m.stretches.iter().any(|s| s.1);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let r = (x1 - x0).hypot(y1 - y0) / 2.0 + 15.0;
    let dash = if used {
        ""
    } else {
        r#" stroke-dasharray="6 4""#
    };
    let _ = writeln!(
        out,
        r#"<circle cx="{cx:.2}" cy="{cy:.2}" r="{r:.2}" fill="none" stroke="{}" stroke-width="3"{dash}/>"#,
        m.colour
    );
    // above the ring; the text unflipped
    let _ = writeln!(
        out,
        r#"<text transform="translate({cx:.2} {:.2}) scale(1 -1)" text-anchor="middle" font-family="sans-serif" font-size="24" font-weight="bold" fill="{}">{}</text>"#,
        cy + r + 4.0,
        m.colour,
        m.label
    );
}

/// Edges in red (left) and blue (right), other laps in grey, the game's
/// own edge points (LMU) as small dots and the marks on top.
pub fn render(
    left: &[P],
    right: &[P],
    laps: &[&[P]],
    game: &[P],
    marks: &[Mark],
    report: &[String],
) -> String {
    let all = left.iter().chain(right).chain(
        marks
            .iter()
            .flat_map(|m| m.stretches.iter().flat_map(|s| &s.0)),
    );
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in all {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    let m = 30.0;
    let (w, h) = (x1 - x0 + 2.0 * m, y1 - y0 + 2.0 * m);
    let head = 14.0 * (report.len() as f64 + 1.0);
    let mut s = String::new();
    let _ = writeln!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 {} {w:.0} {:.0}" width="{:.0}" height="{:.0}" style="background:#fff">"#,
        -head,
        h + head,
        w * 2.0,
        (h + head) * 2.0
    );
    for (i, line) in report.iter().enumerate() {
        let _ = writeln!(
            s,
            r#"<text x="4" y="{}" font-family="sans-serif" font-size="10">{}</text>"#,
            -head + 14.0 * (i as f64 + 1.0),
            line.replace('&', "&amp;").replace('<', "&lt;")
        );
    }
    // y points north: flip
    let _ = writeln!(
        s,
        r#"<g transform="translate({:.2} {:.2}) scale(1 -1)">"#,
        m - x0,
        y1 + m
    );
    for lap in laps {
        path(&mut s, lap, "#888", 0.2);
    }
    path(&mut s, left, "#d33", 0.25);
    path(&mut s, right, "#36c", 0.25);
    for p in game {
        let _ = writeln!(
            s,
            r##"<circle cx="{:.2}" cy="{:.2}" r="0.2" fill="#2a7"/>"##,
            p[0], p[1]
        );
    }
    for m in marks {
        mark(&mut s, m);
    }
    s.push_str("</g>\n</svg>\n");
    s
}
