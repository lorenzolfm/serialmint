import { timestampDate, timestampFromDate } from '@bufbuild/protobuf/wkt';
import type { Duration, Timestamp } from '@bufbuild/protobuf/wkt';

const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const UTC_LOCAL_PATTERN = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/;
const UTC_LOCAL_MS_MIN = Date.parse('0001-01-01T00:00:00.000Z');
const UTC_LOCAL_MS_MAX = Date.parse('9999-12-31T23:59:59.999Z');

export const CLOCK_TICK_MS = 15_000;

const grouped = new Intl.NumberFormat('en-US');
const compacted = new Intl.NumberFormat('en-US', { notation: 'compact', maximumFractionDigits: 1 });
const relative = new Intl.RelativeTimeFormat('en-US', { numeric: 'auto' });

export function number(value: bigint | number): string {
	return grouped.format(value);
}

export function compact(value: bigint | number): string {
	return compacted.format(value);
}

export function sats(value: bigint | number): string {
	return `${grouped.format(value)} sat`;
}

export function percent(part: bigint, whole: bigint): number {
	if (whole <= 0n) return part > 0n ? 100 : 0;
	return Number((part * 1000n) / whole) / 10;
}

export function dateTime(at: Timestamp | undefined): string {
	if (at === undefined) return 'Never';
	return `${timestampDate(at).toISOString().slice(0, 19).replace('T', ' ')} UTC`;
}

export function day(at: Timestamp | undefined): string {
	if (at === undefined) return '';
	return timestampDate(at).toLocaleDateString('en-US', {
		month: 'short',
		day: 'numeric',
		timeZone: 'UTC'
	});
}

export function ago(at: Timestamp | undefined, now: Date = new Date()): string {
	if (at === undefined) return 'never';
	const seconds = Math.round((timestampDate(at).getTime() - now.getTime()) / 1000);
	const size = Math.abs(seconds);
	if (size < MINUTE) return relative.format(seconds, 'second');
	if (size < HOUR) return relative.format(Math.trunc(seconds / MINUTE), 'minute');
	if (size < DAY) return relative.format(Math.trunc(seconds / HOUR), 'hour');
	return relative.format(Math.trunc(seconds / DAY), 'day');
}

export function duration(value: Duration | undefined): string {
	if (value === undefined) return 'not set';
	const seconds = Number(value.seconds);
	if (seconds >= DAY && seconds % DAY === 0) return `${number(seconds / DAY)} d`;
	if (seconds >= HOUR && seconds % HOUR === 0) return `${number(seconds / HOUR)} h`;
	if (seconds >= MINUTE && seconds % MINUTE === 0) return `${number(seconds / MINUTE)} min`;
	return `${number(seconds)} s`;
}

export function short(id: string): string {
	return id.length > 18 ? `${id.slice(0, 8)}…${id.slice(-8)}` : id;
}

export function plural(count: bigint | number, one: string, many = `${one}s`): string {
	return `${number(count)} ${BigInt(count) === 1n ? one : many}`;
}

export function utcTimestamp(local: string): Timestamp | null {
	const at = new Date(`${local}Z`);
	return local === '' || Number.isNaN(at.getTime()) ? null : timestampFromDate(at);
}

export function utcLocal(epochMs: number): string {
	if (!Number.isFinite(epochMs)) throw new RangeError('epochMs must be finite');
	if (epochMs < UTC_LOCAL_MS_MIN) throw new RangeError('epochMs must not precede year 0001 UTC');
	if (epochMs > UTC_LOCAL_MS_MAX) throw new RangeError('epochMs must not exceed year 9999 UTC');
	const formatted = new Date(epochMs).toISOString().slice(0, 16);
	if (!UTC_LOCAL_PATTERN.test(formatted)) {
		throw new RangeError('UTC local timestamp must match YYYY-MM-DDTHH:mm');
	}
	return formatted;
}

export function utcClock(epochMs: number = Date.now()): string {
	return `${utcLocal(epochMs).replace('T', ' ')} UTC`;
}

export function roundUp(values: readonly bigint[]): bigint {
	const most = values.reduce((larger, value) => (value > larger ? value : larger), 0n);
	if (most <= 10n) return most > 0n ? 10n : 0n;
	const size = 10n ** BigInt(most.toString().length - 1);
	for (const step of [size, 2n * size, (5n * size) / 2n, 5n * size]) if (most <= step) return step;
	return 10n * size;
}
