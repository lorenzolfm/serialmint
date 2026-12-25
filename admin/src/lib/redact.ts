export const HIDDEN = '[redacted]';

const SECRET_KEYS =
	/^(secret|c|c_|witness|proofs?|preimage|password|token|macaroon|seed|signature|dleq)$/i;

const SECRET_TEXT: readonly RegExp[] = [
	/cashu[ab][a-z0-9_=-]+/gi,
	/\bln(?:bc|tb|bcrt|tbs)[a-z0-9]{20,}/gi,
	/serialmint_mcp_[\w-]+/gi,
	/bearer\s+\S+/gi
];

const EMAIL = /([a-z0-9])[a-z0-9._%+-]{0,63}@([a-z0-9.-]+\.[a-z]{2,})/gi;

export function redactText(text: string): string {
	const hidden = SECRET_TEXT.reduce((left, pattern) => left.replace(pattern, HIDDEN), text);
	return hidden.replace(EMAIL, '$1***@$2');
}

export function redactValue(value: unknown): unknown {
	if (typeof value === 'string') return redactText(value);
	if (Array.isArray(value)) return value.map(redactValue);
	if (value === null || typeof value !== 'object') return value;
	return Object.fromEntries(
		Object.entries(value).map(([key, inner]) => [
			key,
			SECRET_KEYS.test(key) ? HIDDEN : redactValue(inner)
		])
	);
}

export function redactJson(text: string): string {
	try {
		return JSON.stringify(redactValue(JSON.parse(text)), null, 2);
	} catch {
		return redactText(text);
	}
}
