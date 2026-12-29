import { timestampDate } from '@bufbuild/protobuf/wkt';
import type { Timestamp } from '@bufbuild/protobuf/wkt';
import { utcLocal, utcTimestamp } from '#lib/format.ts';

export const MINUTE_MS = 60_000;
export const HOUR_MS = 60 * MINUTE_MS;
export const DAY_MS = 24 * HOUR_MS;

export interface ExpiryPreset {
	readonly label: string;
	readonly offsetMs: number;
}

export interface ExpiryMessages {
	readonly empty: string;
	readonly invalid: string;
	readonly past: string;
	readonly tooLate: string;
}

export interface ExpiryOptions {
	readonly lifetimeMsMax: number;
	readonly messages: ExpiryMessages;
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

export function maxExpiryMinuteMs(nowMs: number, lifetimeMsMax: number): number {
	assert(Number.isFinite(nowMs), 'nowMs must be finite');
	assert(Number.isFinite(lifetimeMsMax), 'lifetimeMsMax must be finite');
	assert(lifetimeMsMax > MINUTE_MS, 'lifetimeMsMax must exceed one minute');
	const limitMs = nowMs + lifetimeMsMax;
	assert(Number.isFinite(limitMs), 'nowMs + lifetimeMsMax must be finite');
	const maxMs = wholeMinuteFloorMs(limitMs);
	assert(maxMs <= limitMs, 'max expiry minute must not exceed limitMs');
	assert(maxMs >= nextWholeMinuteMs(nowMs), 'max expiry minute must not precede min expiry');
	return maxMs;
}

export function presetExpiryLocal(offsetMs: number, nowMs: number, lifetimeMsMax: number): string {
	assert(Number.isFinite(offsetMs), 'offsetMs must be finite');
	assert(offsetMs >= MINUTE_MS, 'offsetMs must be at least one minute');
	assert(Number.isFinite(nowMs), 'nowMs must be finite');
	assert(Number.isFinite(lifetimeMsMax), 'lifetimeMsMax must be finite');
	assert(offsetMs <= lifetimeMsMax, 'offsetMs must not exceed lifetimeMsMax');
	const targetMs = nowMs + offsetMs;
	assert(Number.isFinite(targetMs), 'nowMs + offsetMs must be finite');
	const presetMs = wholeMinuteFloorMs(targetMs);
	assert(presetMs >= nextWholeMinuteMs(nowMs), 'preset must not precede min expiry minute');
	assert(
		presetMs <= maxExpiryMinuteMs(nowMs, lifetimeMsMax),
		'preset must not exceed max expiry minute'
	);
	return utcLocal(presetMs);
}

export function checkExpiry(raw: string, nowMs: number, options: ExpiryOptions): ExpiryCheck {
	assert(Number.isFinite(nowMs), 'nowMs must be finite');
	assert(Number.isFinite(options.lifetimeMsMax), 'lifetimeMsMax must be finite');
	assert(options.lifetimeMsMax > 0, 'lifetimeMsMax must be positive');
	const limitMs = nowMs + options.lifetimeMsMax;
	assert(Number.isFinite(limitMs), 'nowMs + lifetimeMsMax must be finite');
	if (raw === '') return { kind: 'empty', message: options.messages.empty };
	const timestamp = utcTimestamp(raw);
	if (timestamp === null) {
		return { kind: 'invalid', message: options.messages.invalid };
	}
	const targetMs = timestampDate(timestamp).getTime();
	assert(Number.isFinite(targetMs), 'targetMs must be finite');
	if (targetMs <= nowMs) return { kind: 'invalid', message: options.messages.past };
	if (targetMs > limitMs) {
		return { kind: 'invalid', message: options.messages.tooLate };
	}
	assert(targetMs > nowMs, 'valid expiry must be after nowMs');
	assert(targetMs <= limitMs, 'valid expiry must not exceed limitMs');
	return { kind: 'valid', timestamp };
}
