import { timestampDate } from '@bufbuild/protobuf/wkt';
import type { Timestamp } from '@bufbuild/protobuf/wkt';
import { utcTimestamp } from '#lib/format.ts';

export const MINUTE_MS = 60_000;

export interface ExpiryMessages {
	readonly empty: string;
	readonly invalid: string;
	readonly past: string;
	readonly tooLate: string;
}

export interface ExpiryOptions {
	readonly maxLifetimeMs: number;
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

export function maxExpiryMinuteMs(nowMs: number, maxLifetimeMs: number): number {
	assert(Number.isFinite(nowMs), 'nowMs must be finite');
	assert(
		Number.isFinite(maxLifetimeMs) && maxLifetimeMs > MINUTE_MS,
		'maxLifetimeMs must be finite and exceed one minute'
	);
	const maxMs = wholeMinuteFloorMs(nowMs + maxLifetimeMs);
	assert(maxMs <= nowMs + maxLifetimeMs, 'max expiry minute must not exceed maxLifetimeMs');
	assert(maxMs >= nextWholeMinuteMs(nowMs), 'max expiry minute must not precede min expiry');
	return maxMs;
}

export function checkExpiry(raw: string, nowMs: number, options: ExpiryOptions): ExpiryCheck {
	assert(Number.isFinite(nowMs), 'nowMs must be finite');
	assert(
		Number.isFinite(options.maxLifetimeMs) && options.maxLifetimeMs > 0,
		'maxLifetimeMs must be finite and positive'
	);
	if (raw === '') return { kind: 'empty', message: options.messages.empty };
	const timestamp = utcTimestamp(raw);
	if (timestamp === null) {
		return { kind: 'invalid', message: options.messages.invalid };
	}
	const targetMs = timestampDate(timestamp).getTime();
	assert(Number.isFinite(targetMs), 'targetMs must be finite');
	if (targetMs <= nowMs) return { kind: 'invalid', message: options.messages.past };
	if (targetMs > nowMs + options.maxLifetimeMs) {
		return { kind: 'invalid', message: options.messages.tooLate };
	}
	assert(targetMs > nowMs, 'valid expiry must be after nowMs');
	assert(targetMs <= nowMs + options.maxLifetimeMs, 'valid expiry must not exceed maxLifetimeMs');
	return { kind: 'valid', timestamp };
}
