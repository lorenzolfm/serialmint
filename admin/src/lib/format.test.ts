import { durationFromMs } from '@bufbuild/protobuf/wkt';
import { expect, test } from 'vitest';
import {
	CLOCK_TICK_MS,
	ago,
	dateTime,
	duration,
	percent,
	plural,
	roundUp,
	sats,
	short,
	utcClock,
	utcLocal,
	utcTimestamp
} from '#lib/format.ts';
import { hex32, reasonProblem, wholeNumber } from '#lib/parse.ts';
import { at } from '../test/backend.ts';

test('amounts past 2^53 keep every digit', () => {
	expect(sats(9_007_199_254_740_993n)).toBe('9,007,199,254,740,993 sat');
});

test('a percentage has one decimal and an empty whole is never a division by zero', () => {
	expect(percent(1n, 3n)).toBe(33.3);
	expect(percent(0n, 0n)).toBe(0);
	expect(percent(5n, 0n)).toBe(100);
});

test('times are shown in UTC', () => {
	expect(dateTime(at('2026-12-23T14:03:18Z'))).toBe('2026-12-23 14:03:18 UTC');
	expect(dateTime(undefined)).toBe('Never');
	expect(dateTime(utcTimestamp('2026-12-23T14:03') ?? undefined)).toBe('2026-12-23 14:03:00 UTC');
	expect(utcTimestamp('')).toBeNull();
	expect(utcTimestamp('soon')).toBeNull();
});

test('an age picks the largest whole unit', () => {
	const now = new Date('2026-12-23T12:00:00Z');
	expect(ago(at('2026-12-23T11:59:30Z'), now)).toBe('30 seconds ago');
	expect(ago(at('2026-12-23T10:01:00Z'), now)).toBe('1 hour ago');
	expect(ago(at('2026-12-20T12:00:00Z'), now)).toBe('3 days ago');
});

test('durations use the largest unit that divides them', () => {
	expect(duration(durationFromMs(90_000))).toBe('90 s');
	expect(duration(durationFromMs(600_000))).toBe('10 min');
	expect(duration(durationFromMs(86_400_000))).toBe('1 d');
});

test('counts and long identifiers read naturally', () => {
	expect(plural(1n, 'melt')).toBe('1 melt');
	expect(plural(2, 'melt')).toBe('2 melts');
	expect(short('0123456789abcdef0123456789abcdef')).toBe('01234567…89abcdef');
	expect(short('00abcdef01234567')).toBe('00abcdef01234567');
});

test('only whole, unsigned amounts are taken', () => {
	expect(wholeNumber(' 1,234 ')).toBe(1234n);
	expect(wholeNumber('12,345,678')).toBe(12_345_678n);
	expect(wholeNumber('9'.repeat(15))).toBe(999_999_999_999_999n);
	const misplaced = ['1,5', '1,50', '1234,567', ',123', '1,', '1,,234'];
	for (const bad of ['', '-1', '1.5', '1e3', 'ten', '9'.repeat(16), ...misplaced]) {
		expect(wholeNumber(bad), bad).toBeNull();
	}
});

test('a preimage is 32 bytes of hex', () => {
	expect(hex32(`${'AB'.repeat(32)} `)).toBe('ab'.repeat(32));
	expect(hex32('ab'.repeat(31))).toBeNull();
	expect(hex32('zz'.repeat(32))).toBeNull();
});

test('a reason is not blank and fits in 1024 bytes', () => {
	expect(reasonProblem('paid by hand')).toBeNull();
	expect(reasonProblem('é'.repeat(512))).toBeNull();
	expect(reasonProblem('  ')).toBe('Enter a reason for the admin log.');
	expect(reasonProblem('é'.repeat(513))).toBe('Keep the reason within 1,024 bytes.');
});

test('a chart scale ends on a round number at or above the largest value', () => {
	expect(roundUp([])).toBe(0n);
	expect(roundUp([0n, 3n])).toBe(10n);
	expect(roundUp([200_100n, 5n])).toBe(250_000n);
	expect(roundUp([250_001n])).toBe(500_000n);
	expect(roundUp([200_000n])).toBe(200_000n);
	expect(roundUp([600n])).toBe(1000n);
});

test('utcLocal formats finite epoch ms and rejects non-finite or out-of-range values', () => {
	expect(utcLocal(Date.UTC(2026, 11, 27, 14, 25, 30, 999))).toBe('2026-12-27T14:25');
	expect(utcLocal(Date.UTC(2026, 0, 1, 0, 0, 0))).toBe('2026-01-01T00:00');
	expect(utcLocal(Date.parse('0001-01-01T00:00:00.000Z'))).toBe('0001-01-01T00:00');
	expect(utcLocal(Date.parse('9999-12-31T23:59:59.999Z'))).toBe('9999-12-31T23:59');
	for (const bad of [
		Number.NaN,
		Number.POSITIVE_INFINITY,
		Number.NEGATIVE_INFINITY,
		8.64e15 + 1,
		Date.UTC(10_000, 0, 1),
		Date.parse('0000-12-31T23:59:59.999Z'),
		Date.UTC(-1, 0, 1)
	]) {
		expect(() => utcLocal(bad)).toThrow(RangeError);
	}
});

test('utcClock formats epoch milliseconds in UTC and exports the 15-second tick', () => {
	expect(CLOCK_TICK_MS).toBe(15_000);
	const instant = Date.UTC(2026, 11, 26, 8, 45, 59);
	expect(utcClock(instant)).toBe('2026-12-26 08:45 UTC');
	expect(utcClock()).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2} UTC$/);
	expect(() => utcClock(Number.NaN)).toThrow(RangeError);
	expect(() => utcClock(Number.POSITIVE_INFINITY)).toThrow(RangeError);
	expect(() => utcClock(Date.parse('0000-12-31T23:59:59.999Z'))).toThrow(RangeError);
});
