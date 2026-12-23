import type { Proof } from '#lib/api/webauthn.ts';

export type SecondFactor =
	| { case: 'totpCode'; value: string }
	| { case: 'recoveryCode'; value: string }
	| { case: 'none'; value: Record<string, never> };

export function secondFactor(text: string): SecondFactor {
	const code = text.replace(/\s/g, '');
	if (code === '') return { case: 'none', value: {} };
	if (/^\d{6}$/.test(code)) return { case: 'totpCode', value: code };
	return { case: 'recoveryCode', value: text.trim() };
}

export function passwordProof(password: string, code: string): Proof {
	return { by: { case: 'password', value: { password, secondFactor: secondFactor(code) } } };
}
