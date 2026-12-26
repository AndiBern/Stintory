// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * The tracks' edge lines (white lines) from `assets/tracks/` (made with
 * tools/track-edges): `games.json` maps a game's track key to a layout and
 * the rotation and shift from the layout's coordinates to the game's. The
 * layouts are loaded when a track needs them.
 */

import type { DrivenArea } from '#lib/api/index.ts';
import games from '../../../../assets/tracks/games.json';

/** A game's entry in games.json. */
export interface TrackEntry {
	layout: string;
	/** counter-clockwise, around the origin */
	rotation_deg: number;
	/** x, y */
	shift_m: number[];
}

/** A layout file: the two edges in the coordinates of its own game. */
export interface Layout {
	id: string;
	left: [number, number][];
	right: [number, number][];
}

/** Two borders in a game's coordinates (pos_x, pos_y), as x, y pairs. */
export interface TrackEdges {
	left: Float64Array;
	right: Float64Array;
}

const entries = games as Record<string, TrackEntry>;

const layouts = import.meta.glob<Layout>('../../../../assets/tracks/layouts/*.json', {
	import: 'default'
});

/** The layout file's loader for an id, if there is one. */
function loader(id: string): (() => Promise<Layout>) | undefined {
	const key = Object.keys(layouts).find((path) => path.endsWith(`/layouts/${id}.json`));
	return key ? layouts[key] : undefined;
}

/** True if there are edge lines for the track. */
export function hasEdges(trackKey: string | undefined): boolean {
	const entry = trackKey ? entries[trackKey] : undefined;
	return entry !== undefined && loader(entry.layout) !== undefined;
}

/** A layout's line turned and moved into a game's coordinates. */
export function place(line: [number, number][], entry: TrackEntry): Float64Array {
	const a = (entry.rotation_deg * Math.PI) / 180;
	const c = Math.cos(a);
	const s = Math.sin(a);
	const dx = entry.shift_m[0] ?? 0;
	const dy = entry.shift_m[1] ?? 0;
	const out = new Float64Array(line.length * 2);
	line.forEach(([x, y], i) => {
		out[2 * i] = x * c - y * s + dx;
		out[2 * i + 1] = x * s + y * c + dy;
	});
	return out;
}

/** The area the user drove, for tracks without edge lines. */
export interface DrivenBorders extends TrackEdges {
	/** number of laps it's made of */
	laps: number;
}

export function drivenBorders(area: DrivenArea): DrivenBorders {
	return {
		laps: area.laps,
		left: Float64Array.from(area.left.flat()),
		right: Float64Array.from(area.right.flat())
	};
}

const cache = new Map<string, Promise<TrackEdges | null>>();

/** The track's edges in its game's coordinates; null if there are none. */
export function loadEdges(trackKey: string | undefined): Promise<TrackEdges | null> {
	if (!trackKey) return Promise.resolve(null);
	let edges = cache.get(trackKey);
	if (!edges) {
		const entry = entries[trackKey];
		const load = entry ? loader(entry.layout) : undefined;
		edges =
			entry && load
				? load().then((l) => ({ left: place(l.left, entry), right: place(l.right, entry) }))
				: Promise.resolve(null);
		// a failed load may be tried again
		edges.catch(() => cache.delete(trackKey));
		cache.set(trackKey, edges);
	}
	return edges;
}
