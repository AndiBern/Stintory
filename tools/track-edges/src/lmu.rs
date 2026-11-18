// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! LMU only: the game's own track edge, to check driven edges against.
//!
//! The scoring data has the car's lateral position from the game's "center"
//! path (`path_lateral`, + = right) and the track edge on the car's side
//! (`track_edge`, same sign). LMU's edge is the white line (measured at
//! Silverstone: with the tyres on the line the edge was 1.00 m from the
//! centre of a GT3 car).

use sy_model::capture::RawRecord;
use sy_source_lmu::records::{KIND_SCORING, KIND_TELEMETRY, Scoring, Telemetry};

use crate::geom::{P, dist, left_normal};

/// One edge point reported by the game.
pub struct GameEdge {
    /// Index of the lap being driven (the recorder's lap order)
    pub lap: usize,
    /// Edge position in the map plane
    pub point: P,
    /// Distance from the car's centre to the edge on its side, m
    /// (negative: the car centre is beyond the edge)
    pub gap: f64,
}

#[derive(Default)]
pub struct Collector {
    pub edges: Vec<GameEdge>,
    pos: Option<P>,
    prev: Option<P>,
    speed: f64,
}

impl Collector {
    /// Feeds a raw record; `lap` is the index the lap being driven will get.
    pub fn feed(&mut self, rec: &RawRecord, lap: usize) {
        if rec.kind == KIND_TELEMETRY {
            let Ok(t) = Telemetry::parse(&rec.payload) else {
                return;
            };
            // map plane: pos_x = x, pos_y = z (as in the LMU decoder)
            let p = [t.pos[0], t.pos[2]];
            if let Some(cur) = self.pos
                && dist(cur, p) > 0.3
            {
                self.prev = Some(cur);
                self.pos = Some(p);
            }
            if self.pos.is_none() {
                self.pos = Some(p);
            }
            self.speed = t.speed();
        } else if rec.kind == KIND_SCORING {
            let Ok(s) = Scoring::parse(&rec.payload) else {
                return;
            };
            let v = &s.player;
            let (Some(p), Some(q)) = (self.pos, self.prev) else {
                return;
            };
            if self.speed < 3.0 || v.in_pits || v.track_edge.abs() < 1.0 {
                return;
            }
            let d = [p[0] - q[0], p[1] - q[1]];
            let l = d[0].hypot(d[1]);
            let n = left_normal([d[0] / l, d[1] / l]);
            // + lateral = right, so the edge is at -(edge - lat) along left
            let off = v.track_edge - v.path_lateral;
            self.edges.push(GameEdge {
                lap,
                point: [p[0] - off * n[0], p[1] - off * n[1]],
                gap: v.track_edge.abs() - v.path_lateral.abs(),
            });
        }
    }
}
