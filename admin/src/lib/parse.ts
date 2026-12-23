export function wholeNumber(text: string): bigint | null {
	const digits = text.trim().replaceAll(',', '');
	return /^\d{1,15}$/.test(digits) ? BigInt(digits) : null;
}

export function hex32(text: string): string | null {
	const hex = text.trim().toLowerCase();
	return /^[0-9a-f]{64}$/.test(hex) ? hex : null;
}

export function reasonGiven(text: string): boolean {
	return text.trim() !== '' && new TextEncoder().encode(text).length <= 1024;
}
