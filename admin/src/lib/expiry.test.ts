import { expect, test } from 'vitest';
import {
	DAY_MS,
	EXPIRY_PRESETS_MAX,
	HOUR_MS,
	MINUTE_MS,
	assertExpiryPresets,
	checkExpiry,
	maxExpiryMinuteMs,
	nextWholeMinuteMs,
	presetExpiryLocal,
	wholeMinuteFloorMs
} from '#lib/expiry.ts';
import type { ExpiryOptions, ExpiryPreset } from '#lib/expiry.ts';
import { at } from '../test/backend.ts';

const LIFETIME_MS_MAX = DAY_MS;
const OPTIONS: ExpiryOptions = {
	lifetimeMsMax: LIFETIME_MS_MAX,
	messages: {
		empty: 'Enter an expiry.',
		invalid: 'Enter a valid UTC time.',
		past: 'Choose a future UTC time.',
		tooLate: 'Choose a UTC time within 24 hours.'
	}
};

test('whole-minute helpers clamp mid-minute and exact-minute timestamps', () => {
	const midMinute = Date.UTC(2026, 11, 27, 14, 25, 30, 500);
	expect(wholeMinuteFloorMs(midMinute)).toBe(Date.UTC(2026, 11, 27, 14, 25, 0));
	expect(nextWholeMinuteMs(midMinute)).toBe(Date.UTC(2026, 11, 27, 14, 26, 0));
	expect(maxExpiryMinuteMs(midMinute, LIFETIME_MS_MAX)).toBe(Date.UTC(2026, 11, 28, 14, 25, 0));

	const exactMinute = Date.UTC(2026, 11, 27, 14, 25, 0);
	expect(wholeMinuteFloorMs(exactMinute)).toBe(Date.UTC(2026, 11, 27, 14, 25, 0));
	expect(nextWholeMinuteMs(exactMinute)).toBe(Date.UTC(2026, 11, 27, 14, 26, 0));
	expect(maxExpiryMinuteMs(exactMinute, LIFETIME_MS_MAX)).toBe(Date.UTC(2026, 11, 28, 14, 25, 0));
});

test('whole-minute helpers reject non-finite inputs, overflow, and too-short max lifetimes', () => {
	const nowMs = Date.UTC(2026, 11, 27, 14, 25, 0);
	for (const bad of [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY]) {
		expect(() => wholeMinuteFloorMs(bad)).toThrow(RangeError);
		expect(() => nextWholeMinuteMs(bad)).toThrow(RangeError);
		expect(() => maxExpiryMinuteMs(bad, LIFETIME_MS_MAX)).toThrow(RangeError);
		expect(() => maxExpiryMinuteMs(nowMs, bad)).toThrow(RangeError);
	}
	expect(() => maxExpiryMinuteMs(Number.MAX_VALUE, Number.MAX_VALUE)).toThrow(RangeError);
	expect(() => maxExpiryMinuteMs(nowMs, MINUTE_MS)).toThrow(RangeError);
	expect(() => maxExpiryMinuteMs(nowMs, 0)).toThrow(RangeError);
});

test('checkExpiry handles empty, unparseable, past, over-limit, boundary, and valid values', () => {
	const nowMs = Date.UTC(2026, 11, 27, 14, 25, 0);

	expect(checkExpiry('', nowMs, OPTIONS)).toEqual({
		kind: 'empty',
		message: OPTIONS.messages.empty
	});
	expect(checkExpiry('not-a-timestamp', nowMs, OPTIONS)).toEqual({
		kind: 'invalid',
		message: OPTIONS.messages.invalid
	});
	expect(checkExpiry('2026-12-27T14:24', nowMs, OPTIONS)).toEqual({
		kind: 'invalid',
		message: OPTIONS.messages.past
	});
	expect(checkExpiry('2026-12-27T14:25', nowMs, OPTIONS)).toEqual({
		kind: 'invalid',
		message: OPTIONS.messages.past
	});
	expect(checkExpiry('2026-12-28T14:26', nowMs, OPTIONS)).toEqual({
		kind: 'invalid',
		message: OPTIONS.messages.tooLate
	});

	expect(checkExpiry('2026-12-27T14:26', nowMs, OPTIONS)).toEqual({
		kind: 'valid',
		timestamp: at('2026-12-27T14:26:00Z')
	});
	expect(checkExpiry('2026-12-28T14:25', nowMs, OPTIONS)).toEqual({
		kind: 'valid',
		timestamp: at('2026-12-28T14:25:00Z')
	});
	expect(checkExpiry('2026-12-28T00:00', nowMs, OPTIONS)).toEqual({
		kind: 'valid',
		timestamp: at('2026-12-28T00:00:00Z')
	});
});

test('checkExpiry rejects non-finite nowMs, overflow, and non-positive lifetimeMsMax', () => {
	const nowMs = Date.UTC(2026, 11, 27, 14, 25, 0);
	for (const bad of [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY]) {
		expect(() => checkExpiry('2026-12-27T14:26', bad, OPTIONS)).toThrow(RangeError);
		expect(() =>
			checkExpiry('2026-12-27T14:26', nowMs, { ...OPTIONS, lifetimeMsMax: bad })
		).toThrow(RangeError);
	}
	expect(() =>
		checkExpiry('2026-12-27T14:26', Number.MAX_VALUE, {
			...OPTIONS,
			lifetimeMsMax: Number.MAX_VALUE
		})
	).toThrow(RangeError);
	expect(() => checkExpiry('2026-12-27T14:26', nowMs, { ...OPTIONS, lifetimeMsMax: 0 })).toThrow(
		RangeError
	);
	expect(() => checkExpiry('2026-12-27T14:26', nowMs, { ...OPTIONS, lifetimeMsMax: -1 })).toThrow(
		RangeError
	);
});

test('assertExpiryPresets validates preset count, labels, offsets, and defaultPreset', () => {
	const presets: readonly ExpiryPreset[] = [
		{ label: '1 hour', offsetMs: HOUR_MS },
		{ label: '24 hours', offsetMs: DAY_MS }
	];
	expect(() => assertExpiryPresets(presets, LIFETIME_MS_MAX, '24 hours')).not.toThrow();
	expect(() => assertExpiryPresets(presets, LIFETIME_MS_MAX)).not.toThrow();

	expect(() => assertExpiryPresets([], LIFETIME_MS_MAX)).toThrow(RangeError);
	const tooMany = Array.from({ length: EXPIRY_PRESETS_MAX + 1 }, (_, index) => ({
		label: `${index + 1}m`,
		offsetMs: (index + 1) * MINUTE_MS
	}));
	expect(() => assertExpiryPresets(tooMany, LIFETIME_MS_MAX)).toThrow(RangeError);
	expect(() => assertExpiryPresets([{ label: '   ', offsetMs: HOUR_MS }], LIFETIME_MS_MAX)).toThrow(
		RangeError
	);
	expect(() =>
		assertExpiryPresets(
			[
				{ label: '1 hour', offsetMs: HOUR_MS },
				{ label: '1 hour', offsetMs: 2 * HOUR_MS }
			],
			LIFETIME_MS_MAX
		)
	).toThrow(RangeError);
	expect(() =>
		assertExpiryPresets([{ label: 'too short', offsetMs: MINUTE_MS - 1 }], LIFETIME_MS_MAX)
	).toThrow(RangeError);
	expect(() =>
		assertExpiryPresets([{ label: 'too long', offsetMs: LIFETIME_MS_MAX + 1 }], LIFETIME_MS_MAX)
	).toThrow(RangeError);
	expect(() => assertExpiryPresets(presets, MINUTE_MS)).toThrow(RangeError);
	expect(() => assertExpiryPresets(presets, LIFETIME_MS_MAX, 'missing')).toThrow(RangeError);
});

test('presetExpiryLocal floors preset offsets and rejects invalid bounds', () => {
	const nowMs = Date.UTC(2026, 11, 27, 14, 25, 30);
	const oneHour: ExpiryPreset = { label: '1 hour', offsetMs: HOUR_MS };
	const oneDay: ExpiryPreset = { label: '24 hours', offsetMs: DAY_MS };
	expect(presetExpiryLocal(oneHour, nowMs, OPTIONS)).toBe('2026-12-27T15:25');
	expect(presetExpiryLocal(oneDay, nowMs, OPTIONS)).toBe('2026-12-28T14:25');

	for (const bad of [Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY]) {
		expect(() => presetExpiryLocal({ label: 'bad', offsetMs: bad }, nowMs, OPTIONS)).toThrow(
			RangeError
		);
		expect(() => presetExpiryLocal(oneHour, bad, OPTIONS)).toThrow(RangeError);
		expect(() => presetExpiryLocal(oneHour, nowMs, { ...OPTIONS, lifetimeMsMax: bad })).toThrow(
			RangeError
		);
	}
	expect(() => presetExpiryLocal({ label: '  ', offsetMs: HOUR_MS }, nowMs, OPTIONS)).toThrow(
		RangeError
	);
	expect(() =>
		presetExpiryLocal({ label: 'short', offsetMs: MINUTE_MS - 1 }, nowMs, OPTIONS)
	).toThrow(RangeError);
	expect(() =>
		presetExpiryLocal({ label: 'long', offsetMs: LIFETIME_MS_MAX + 1 }, nowMs, OPTIONS)
	).toThrow(RangeError);
	expect(() =>
		presetExpiryLocal({ label: '1m', offsetMs: MINUTE_MS }, nowMs, {
			...OPTIONS,
			lifetimeMsMax: MINUTE_MS
		})
	).toThrow(RangeError);
	expect(() =>
		presetExpiryLocal({ label: 'max', offsetMs: Number.MAX_VALUE }, Number.MAX_VALUE, {
			...OPTIONS,
			lifetimeMsMax: Number.MAX_VALUE
		})
	).toThrow(RangeError);
});
