import { Code, ConnectError } from '@connectrpc/connect';
import { render, screen, waitFor } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import PasswordForm from '#lib/components/PasswordForm.svelte';
import TotpPanel from '#lib/components/TotpPanel.svelte';
import { session } from '#lib/state/session.svelte.ts';
import { ME, passkey, sent, signedIn, unavailable } from './backend.ts';
import { press, submit, type } from './page.ts';

const ENROLMENT = { otpauthUri: 'otpauth://totp/serialmint:ada?secret=JBSWY3DP' };
const RECOVERY = { recoveryCodes: ['aaaa-bbbb', 'cccc-dddd'] };

test('a failed TOTP confirmation keeps the password and clears the code', async () => {
	await signedIn([], {
		enrolTotp: () => ENROLMENT,
		confirmTotp: () => {
			throw new ConnectError('wrong password or code', Code.PermissionDenied);
		}
	});
	render(TotpPanel);
	await press('Set up an authenticator app');
	await screen.findByText('JBSWY3DP');
	await type('Current password', 'correct horse battery');
	await type('Code from the app', '123456');
	await submit(document.body);
	expect(await screen.findByRole('alert')).toBeTruthy();
	expect((screen.getByLabelText('Current password') as HTMLInputElement).value).toBe(
		'correct horse battery'
	);
	expect((screen.getByLabelText('Code from the app') as HTMLInputElement).value).toBe('');
});

test('retrying TOTP confirmation succeeds without retyping and clears both fields', async () => {
	passkey();
	let attempts = 0;
	let totpOn = false;
	const confirmTotp = vi.fn(() => {
		attempts += 1;
		if (attempts === 1) return unavailable();
		totpOn = true;
		return RECOVERY;
	});
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, totpOn }),
		enrolTotp: () => ENROLMENT,
		confirmTotp,
		removeTotp: () => {
			totpOn = false;
			return {};
		}
	});
	render(TotpPanel);
	await press('Set up an authenticator app');
	await screen.findByText('JBSWY3DP');
	await type('Current password', 'correct horse battery');
	await type('Code from the app', '123456');
	await submit(document.body);
	expect((await screen.findByRole('alert')).textContent).toContain('unavailable');
	expect((screen.getByLabelText('Current password') as HTMLInputElement).value).toBe(
		'correct horse battery'
	);
	expect((screen.getByLabelText('Code from the app') as HTMLInputElement).value).toBe('');

	await type('Code from the app', '654321');
	await submit(document.body);
	expect(await screen.findByText('aaaa-bbbb')).toBeTruthy();
	expect(sent(confirmTotp, 1)).toMatchObject({
		password: 'correct horse battery',
		totpCode: '654321'
	});

	await press('I saved them');
	await press('Remove authenticator app');
	await submit();
	await screen.findByRole('button', { name: 'Set up an authenticator app' });
	await press('Set up an authenticator app');
	await screen.findByText('JBSWY3DP');
	expect((screen.getByLabelText('Current password') as HTMLInputElement).value).toBe('');
	expect((screen.getByLabelText('Code from the app') as HTMLInputElement).value).toBe('');
});

test('cancelling TOTP setup clears both the password and the code', async () => {
	await signedIn([], { enrolTotp: () => ENROLMENT });
	render(TotpPanel);
	await press('Set up an authenticator app');
	await screen.findByText('JBSWY3DP');
	await type('Current password', 'correct horse battery');
	await type('Code from the app', '123456');
	await press('Cancel');
	await press('Set up an authenticator app');
	await screen.findByText('JBSWY3DP');
	expect((screen.getByLabelText('Current password') as HTMLInputElement).value).toBe('');
	expect((screen.getByLabelText('Code from the app') as HTMLInputElement).value).toBe('');
});

test('PasswordForm hides the second-factor field when TOTP is off', async () => {
	const changePassword = vi.fn(() => ({}));
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, totpOn: false }),
		changePassword
	});
	render(PasswordForm, { onchanged: async () => {} });
	expect(screen.queryByLabelText(/^Authenticator or recovery code/)).toBeNull();
	await type('Current password', 'old long password');
	await type(/^New password At least/, 'a brand new password');
	await type('New password again', 'a brand new password');
	await submit(document.body);
	await waitFor(() => expect(changePassword).toHaveBeenCalledOnce());
	expect(sent(changePassword)).toMatchObject({
		currentPassword: 'old long password',
		newPassword: 'a brand new password',
		secondFactor: { case: 'none' }
	});
});

test('PasswordForm requires a second-factor code when TOTP is on', async () => {
	const changePassword = vi.fn(() => ({}));
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, totpOn: true }),
		changePassword
	});
	render(PasswordForm, { onchanged: async () => {} });
	const codeInput = screen.getByLabelText(/^Authenticator or recovery code/) as HTMLInputElement;
	expect(codeInput.required).toBe(true);
	expect(screen.queryByText(/Leave it empty/)).toBeNull();
	expect(
		screen.getByText(/6-digit code from your authenticator app or a recovery code/)
	).toBeTruthy();
	await type('Current password', 'old long password');
	await type(/^New password At least/, 'a brand new password');
	await type('New password again', 'a brand new password');
	await type(/^Authenticator or recovery code/, '123456');
	await submit(document.body);
	await waitFor(() => expect(changePassword).toHaveBeenCalledOnce());
	expect(sent(changePassword)).toMatchObject({
		currentPassword: 'old long password',
		newPassword: 'a brand new password',
		secondFactor: { case: 'totpCode', value: '123456' }
	});
});

test('PasswordForm reacts to session.setTotpOn and never sends a stale code', async () => {
	const changePassword = vi.fn(() => ({}));
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, totpOn: false }),
		changePassword
	});
	render(PasswordForm, { onchanged: async () => {} });
	expect(screen.queryByLabelText(/^Authenticator or recovery code/)).toBeNull();

	session.setTotpOn(true);
	const codeInput = (await screen.findByLabelText(
		/^Authenticator or recovery code/
	)) as HTMLInputElement;
	expect(codeInput.required).toBe(true);
	await type(/^Authenticator or recovery code/, '123456');

	session.setTotpOn(false);
	await waitFor(() =>
		expect(screen.queryByLabelText(/^Authenticator or recovery code/)).toBeNull()
	);

	await type('Current password', 'old long password');
	await type(/^New password At least/, 'a brand new password');
	await type('New password again', 'a brand new password');
	await submit(document.body);
	await waitFor(() => expect(changePassword).toHaveBeenCalledOnce());
	expect(sent(changePassword)).toMatchObject({
		currentPassword: 'old long password',
		newPassword: 'a brand new password',
		secondFactor: { case: 'none' }
	});
});

test('PasswordForm clears a typed code when TOTP turns off and back on', async () => {
	await signedIn([], { whoAmI: () => ({ publicId: ME, totpOn: true }) });
	render(PasswordForm, { onchanged: async () => {} });
	await type(/^Authenticator or recovery code/, '123456');

	session.setTotpOn(false);
	await waitFor(() =>
		expect(screen.queryByLabelText(/^Authenticator or recovery code/)).toBeNull()
	);

	session.setTotpOn(true);
	const codeInput = (await screen.findByLabelText(
		/^Authenticator or recovery code/
	)) as HTMLInputElement;
	expect(codeInput.value).toBe('');
});

test('PasswordForm rejects a blank second-factor code when TOTP is on', async () => {
	const changePassword = vi.fn(() => ({}));
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, totpOn: true }),
		changePassword
	});
	render(PasswordForm, { onchanged: async () => {} });
	await type('Current password', 'old long password');
	await type(/^New password At least/, 'a brand new password');
	await type('New password again', 'a brand new password');
	await type(/^Authenticator or recovery code/, '   ');
	await submit(document.body);
	expect(screen.getByRole('alert').textContent).toContain('authenticator app or a recovery code');
	expect(changePassword).not.toHaveBeenCalled();
	expect((screen.getByLabelText('Current password') as HTMLInputElement).value).toBe(
		'old long password'
	);
});

test('external TOTP activation clears an in-progress setup and its password', async () => {
	await signedIn([], { enrolTotp: () => ENROLMENT });
	render(TotpPanel);
	await press('Set up an authenticator app');
	await screen.findByText('JBSWY3DP');
	await type('Current password', 'correct horse battery');
	await type('Code from the app', '123456');

	session.setTotpOn(true);
	await screen.findByRole('button', { name: 'Remove authenticator app' });

	session.setTotpOn(false);
	await screen.findByRole('button', { name: 'Set up an authenticator app' });
	expect(screen.queryByText('JBSWY3DP')).toBeNull();

	await press('Set up an authenticator app');
	await screen.findByText('JBSWY3DP');
	expect((screen.getByLabelText('Current password') as HTMLInputElement).value).toBe('');
	expect((screen.getByLabelText('Code from the app') as HTMLInputElement).value).toBe('');
});
