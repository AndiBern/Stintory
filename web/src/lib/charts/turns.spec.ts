// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from 'vitest';
import type { CompareData, Turn, TurnLapStats } from '#lib/api/index.ts';
import { byTimeLost, turnNotes, turnRange, turnRows, formatSeconds } from './turns.ts';

function stats(s: Partial<TurnLapStats> = {}): TurnLapStats {
	return {
		timeS: 5,
		timeLostS: 0,
		entryLostS: 0,
		exitLostS: 0,
		topSpeedMps: 50,
		liftM: 297,
		brakeM: 300,
		brakeMax: 0.9,
		brakeReleaseM: 380,
		minSpeedMps: 20,
		minSpeedM: 400,
		minSpeedGear: 2,
		throttleM: 398,
		fullThrottleM: 430,
		exitSpeedMps: 30,
		flatOut: false,
		...s
	};
}

function turn(number: number, start: number, end: number): Turn {
	return {
		number,
		direction: 'right',
		startM: start + 50,
		apexM: start + 100,
		endM: start + 150,
		segmentStartM: start,
		segmentEndM: end,
		minRadiusM: 30
	};
}

describe('turnNotes', () => {
	it('names what the lap does differently, in driving order', () => {
		const lap = stats({
			brakeM: 280,
			minSpeedMps: 19,
			minSpeedGear: 1,
			throttleM: 410,
			fullThrottleM: 445,
			exitSpeedMps: 29
		});
		expect(turnNotes(lap, stats())).toEqual([
			'brakes 20 m earlier',
			'4 km/h slower at the apex',
			'gear 1 instead of 2',
			'on the throttle 12 m later',
			'full throttle 15 m later',
			'4 km/h slower on exit'
		]);
	});

	it('ignores differences that are noise', () => {
		const lap = stats({ brakeM: 302, minSpeedMps: 20.1, throttleM: 395, exitSpeedMps: 30.2 });
		expect(turnNotes(lap, stats())).toEqual([]);
	});

	it('handles turns without braking', () => {
		const flat = stats({ brakeM: null, liftM: null, flatOut: true, throttleM: null });
		const lifting = stats({ brakeM: null, liftM: 290, throttleM: null });
		expect(turnNotes(lifting, flat)).toEqual(['lifts, the reference is flat out']);
		expect(turnNotes(flat, lifting)).toEqual(['flat out, the reference lifts']);
		expect(turnNotes(stats(), lifting)[0]).toBe('brakes, the reference doesn’t');
		expect(turnNotes(lifting, stats())[0]).toBe('doesn’t brake');
		expect(turnNotes(stats({ brakeM: null, liftM: 270, throttleM: null }), lifting)).toEqual([
			'lifts 20 m earlier'
		]);
	});
});

describe('turn rows', () => {
	const data: CompareData = {
		stepM: 1,
		distM: [],
		units: {},
		laps: [],
		turns: {
			turns: [turn(1, 100, 600), turn(2, 600, 1200), turn(3, 1200, 100)],
			laps: [
				{ lapId: 'a', turns: [stats(), stats(), stats()] },
				{
					lapId: 'b',
					turns: [
						stats({ timeLostS: 0.1 }),
						stats({ timeLostS: null }),
						stats({ timeLostS: 0.3, brakeM: 290 })
					]
				}
			]
		}
	};

	it('compares a lap with the reference', () => {
		const rows = turnRows(data, 1);
		expect(rows.map((r) => r.turn.number)).toEqual([1, 2, 3]);
		expect(rows[2].notes).toEqual(['brakes 10 m earlier']);
		expect(turnRows(data, 0)[2].notes).toEqual([]);
		expect(turnRows({ ...data, turns: null }, 1)).toEqual([]);
	});

	it('sorts by time lost, unknown last', () => {
		expect(byTimeLost(turnRows(data, 1)).map((r) => r.turn.number)).toEqual([3, 1, 2]);
	});

	it('shows the last turn up to the lap end', () => {
		expect(turnRange(turn(1, 100, 600), 2000)).toEqual({ min: 100, max: 600 });
		expect(turnRange(turn(3, 1200, 100), 2000)).toEqual({ min: 1200, max: 2000 });
	});

	it('formats seconds with a sign', () => {
		expect(formatSeconds(0.1234)).toBe('+0.123');
		expect(formatSeconds(-0.05)).toBe('−0.050');
		expect(formatSeconds(null)).toBe('–');
	});
});
