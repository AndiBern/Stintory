// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from 'vitest';
import games from '../../../../assets/tracks/games.json';
import { drivenBorders, hasEdges, loadEdges, place } from './track-edges.ts';

describe('place', () => {
	it('turns counter-clockwise, then moves', () => {
		const p = place([[10, 0]], { layout: 'x', rotation_deg: 90, shift_m: [1, 2] });
		expect(p[0]).toBeCloseTo(1);
		expect(p[1]).toBeCloseTo(12);
	});

	it('leaves the layout as it is without rotation and shift', () => {
		const p = place(
			[
				[3, 4],
				[-5, 6]
			],
			{ layout: 'x', rotation_deg: 0, shift_m: [0, 0] }
		);
		expect([...p]).toEqual([3, 4, -5, 6]);
	});
});

describe('drivenBorders', () => {
	it('lists both borders as x, y pairs', () => {
		const b = drivenBorders({
			laps: 5,
			left: [
				[1, 2],
				[3, 4]
			],
			right: [[5, 6]]
		});
		expect(b.laps).toBe(5);
		expect([...b.left]).toEqual([1, 2, 3, 4]);
		expect([...b.right]).toEqual([5, 6]);
	});
});

describe('track data', () => {
	it('has a layout for every game track', () => {
		for (const key of Object.keys(games)) expect(hasEdges(key), key).toBe(true);
	});

	it('loads and places the edges', async () => {
		const lmu = await loadEdges('lmu:silverstone_grand_prix_circuit_wec:5869');
		const f1 = await loadEdges('f1_25:7');
		expect(lmu).not.toBeNull();
		expect(f1).not.toBeNull();
		// same layout, so the same number of points; F1 25's coordinates are
		// turned 0.79° and moved about 46 m
		expect(f1!.left.length).toBe(lmu!.left.length);
		const moved = Math.hypot(f1!.left[0] - lmu!.left[0], f1!.left[1] - lmu!.left[1]);
		expect(moved).toBeGreaterThan(30);
		expect(moved).toBeLessThan(60);
	});

	it('has no edges for unknown tracks', async () => {
		expect(hasEdges('iracing:1')).toBe(false);
		expect(hasEdges(undefined)).toBe(false);
		expect(await loadEdges('iracing:1')).toBeNull();
		expect(await loadEdges('')).toBeNull();
	});
});
