import { expect, test } from 'vitest';
import { HIDDEN, redactJson, redactText } from '#lib/redact.ts';

test('ecash tokens, invoices and bearer tokens are hidden in free text', () => {
	const token = `cashuB${'o2F0'.repeat(20)}`;
	const invoice = `lnbc10u1${'p3pj257'.repeat(10)}`;
	const shown = redactText(`spent ${token} for ${invoice} with Bearer abc.def`);
	expect(shown).toBe(`spent ${HIDDEN} for ${HIDDEN} with ${HIDDEN}`);
});

test('an MCP token is hidden in free text', () => {
	const token = `serialmint_mcp_${'aB3_-'.repeat(8)}xyz`;
	expect(redactText(`refused ${token}.`)).toBe(`refused ${HIDDEN}.`);
});

test('an email keeps only its first letter and its domain', () => {
	expect(redactText('ada@example.com')).toBe('a***@example.com');
});

test('a long payload with no email in it is redacted without a stall', () => {
	const payload = 'ab'.repeat(32 * 1024);
	const started = performance.now();
	expect(redactText(payload)).toBe(payload);
	expect(performance.now() - started).toBeLessThan(500);
});

test('proof secrets and preimages are hidden wherever they sit in JSON', () => {
	const shown = redactJson(
		JSON.stringify({
			quote_digest_hex: 'ab12',
			state_version: 2,
			nested: [{ secret: 's3cret', C: '02ab', preimage: 'ff', proofs: [{ amount: 1 }] }]
		})
	);
	expect(JSON.parse(shown)).toEqual({
		quote_digest_hex: 'ab12',
		state_version: 2,
		nested: [{ secret: HIDDEN, C: HIDDEN, preimage: HIDDEN, proofs: HIDDEN }]
	});
});

test('a payload that is not JSON is still redacted', () => {
	expect(redactJson('ada@example.com {')).toBe('a***@example.com {');
});
