import { timestampDate } from '@bufbuild/protobuf/wkt';
import type { Timestamp } from '@bufbuild/protobuf/wkt';
import { utcTimestamp } from '#lib/format.ts';

export const MINUTE_MS = 60_000;
export const HOUR_MS = 60 * MINUTE_MS;
export const DAY_MS = 24 * HOUR_MS;
export const CLOCK_TICK_MS = 15_000;

const UTC_LOCAL_PATTERN = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/;

export interface ExpiryPreset {
	readonly label: string;
	readonly offsetMs: number;
}

export interface ExpiryMessages {
	readonly empty: string;
	readonly invalid?: string;
	readonly past: string;
	readonly overMax: string;
}

export type ExpiryCheck =
	| { readonly kind: 'empty'; readonly message: string }
	| { readonly kind: 'invalid'; readonly message: string }
	| { readonly kind: 'valid'; readonly timestamp: Timestamp };

function assert(condition: boolean, message: string): asserts condition {
	if (!condition) throw new RangeError(message);
}

export function wholeMinuteFloorMs(epochMs: number): number {
	assert(Number.isFinite(epochMs), 'epochMs must be finite');
	const flooredMs = Math.floor(epochMs / MINUTE_MS) * MINUTE_MS;
	assert(flooredMs <= epochMs, 'floored minute must not exceed epochMs');
	assert(epochMs - flooredMs < MINUTE_MS, 'floored minute must be within one minute of epochMs');
	return flooredMs;
}

export function nextWholeMinuteMs(nowMs: number): number {
	assert(Number.isFinite(nowMs), 'nowMs must be finite');
	const nextMs = wholeMinuteFloorMs(nowMs) + MINUTE_MS;
	assert(nextMs > nowMs, 'next whole minute must be strictly after nowMs');
	assert(nextMs - nowMs <= MINUTE_MS, 'next whole minute must be within one minute of nowMs');
	return nextMs;
}

export function maxExpiryMinuteMs(nowMs: number, maxMs: number): number {
	assert(Number.isFinite(nowMs), 'nowMs must be finite');
	assert(Number.isFinite(maxMs) && maxMs > MINUTE_MS, 'maxMs must exceed one minute');
	const maxMinuteMs = wholeMinuteFloorMs(nowMs + maxMs);
	assert(maxMinuteMs <= nowMs + maxMs, 'max expiry minute must not exceed maxMs');
	assert(maxMinuteMs >= nextWholeMinuteMs(nowMs), 'max expiry minute must not precede min expiry');
	return maxMinuteMs;
}

export function utcLocal(epochMs: number): string {
	assert(Number.isFinite(epochMs), 'epochMs must be finite');
	const formatted = new Date(epochMs).toISOString().slice(0, 16);
	assert(UTC_LOCAL_PATTERN.test(formatted), 'UTC local timestamp must match YYYY-MM-DDTHH:mm');
	return formatted;
}

export function utcClock(epochMs: number): string {
	return `${utcLocal(epochMs).replace('T', ' ')} UTC`;
}

export function presetExpiryLocal(offsetMs: number, nowMs: number, maxMs: number): string {
	assert(Number.isFinite(offsetMs) && offsetMs >= MINUTE_MS, 'preset offset must be >= 1 minute');
	assert(Number.isFinite(maxMs) && offsetMs <= maxMs, 'preset offset must not exceed maxMs');
	const presetMs = wholeMinuteFloorMs(nowMs + offsetMs);
	assert(presetMs >= nextWholeMinuteMs(nowMs), 'preset must not precede min expiry minute');
	assert(presetMs <= maxExpiryMinuteMs(nowMs, maxMs), 'preset must not exceed max expiry minute');
	return utcLocal(presetMs);
}

export function checkUtcExpiry(
	raw: string,
	nowMs: number,
	maxMs: number,
	messages: ExpiryMessages
): ExpiryCheck {
	assert(Number.isFinite(nowMs), 'nowMs must be finite');
	assert(Number.isFinite(maxMs) && maxMs > MINUTE_MS, 'maxMs must exceed one minute');
	if (raw === '') return { kind: 'empty', message: messages.empty };
	const timestamp = utcTimestamp(raw);
	if (timestamp === null) {
		return { kind: 'invalid', message: messages.invalid ?? 'Enter a valid UTC date and time.' };
	}
	const targetMs = timestampDate(timestamp).getTime();
	assert(Number.isFinite(targetMs), 'targetMs must be finite');
	if (targetMs <= nowMs) return { kind: 'invalid', message: messages.past };
	if (targetMs > nowMs + maxMs) return { kind: 'invalid', message: messages.overMax };
	return { kind: 'valid', timestamp };
}
