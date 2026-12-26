import { number } from '#lib/format.ts';

const REASON_BYTES_MAX = 1024;

export function wholeNumber(text: string): bigint | null {
	const written = text.trim();
	if (!/^(\d+|\d{1,3}(,\d{3})+)$/.test(written)) return null;
	const digits = written.replaceAll(',', '');
	return digits.length <= 15 ? BigInt(digits) : null;
}

export function hex32(text: string): string | null {
	const hex = text.trim().toLowerCase();
	return /^[0-9a-f]{64}$/.test(hex) ? hex : null;
}

export function utf8Bytes(text: string): number {
	return new TextEncoder().encode(text).length;
}

export function reasonProblem(text: string): string | null {
	if (text.trim() === '') return 'Enter a reason for the admin log.';
	if (utf8Bytes(text) <= REASON_BYTES_MAX) return null;
	return `Keep the reason within ${number(REASON_BYTES_MAX)} bytes.`;
}
