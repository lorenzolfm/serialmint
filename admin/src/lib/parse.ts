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

export function reasonGiven(text: string): boolean {
	return text.trim() !== '' && new TextEncoder().encode(text).length <= 1024;
}
