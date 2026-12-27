import { render, screen, waitFor } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import { expect, test, vi } from 'vitest';
import { Code } from '@connectrpc/connect';
import Frame from '#lib/components/Frame.svelte';
import TotpPanel from '#lib/components/TotpPanel.svelte';
import { notice } from '#lib/state/notice.svelte.ts';
import { ME, refusal, signedIn } from './backend.ts';
import { press, submit, type } from './page.ts';

const OTPAUTH_URI = 'otpauth://totp/serialmint:admin?secret=JBSWY3DPEHPK3PXP&issuer=serialmint';
const frameBody = createRawSnippet(() => ({ render: () => '<p>Inside</p>' }));

test('focus follows every TOTP transition and completion announces a notice', async () => {
	let finishIdentify: (value: {
		publicId: string;
		permissions: string[];
		totpOn: boolean;
	}) => void = () => {};
	let whoAmICalls = 0;

	await signedIn([], {
		whoAmI: () => {
			whoAmICalls += 1;
			if (whoAmICalls === 1) return { publicId: ME, permissions: [], totpOn: false };
			return new Promise((resolve) => (finishIdentify = resolve));
		},
		enrolTotp: () => ({ otpauthUri: OTPAUTH_URI }),
		confirmTotp: () => ({ recoveryCodes: ['aaaa-bbbb', 'cccc-dddd'] })
	});

	render(TotpPanel);

	const setupButton = screen.getByRole('button', { name: 'Set up an authenticator app' });
	setupButton.focus();
	await press('Set up an authenticator app');

	const setupPrompt = await screen.findByText(
		'Scan this with your authenticator app, then enter the code it shows.'
	);
	await waitFor(() => expect(document.activeElement).toBe(setupPrompt));
	expect(setupPrompt.getAttribute('tabindex')).toBe('-1');

	const cancelButton = screen.getByRole('button', { name: 'Cancel' });
	cancelButton.focus();
	await press('Cancel');

	const setupAgain = await screen.findByRole('button', { name: 'Set up an authenticator app' });
	await waitFor(() => expect(document.activeElement).toBe(setupAgain));

	await press('Set up an authenticator app');
	const promptAgain = await screen.findByText(
		'Scan this with your authenticator app, then enter the code it shows.'
	);
	await waitFor(() => expect(document.activeElement).toBe(promptAgain));

	await type('Current password', 'secret');
	await type('Code from the app', '123456');
	const turnOn = screen.getByRole('button', { name: 'Turn on' });
	turnOn.focus();
	await submit(document.body);

	await waitFor(() => expect(notice.text).toBe('Your authenticator app is on.'));
	await waitFor(() => {
		expect(document.activeElement?.textContent).toContain('Save these recovery codes now.');
	});
	expect(document.activeElement?.getAttribute('tabindex')).toBe('-1');

	finishIdentify({ publicId: ME, permissions: [], totpOn: true });
	await new Promise((resolve) => setTimeout(resolve));
	expect(document.activeElement?.textContent).toContain('Save these recovery codes now.');

	const savedButton = screen.getByRole('button', { name: 'I saved them' });
	savedButton.focus();
	await press('I saved them');

	const removeButton = await screen.findByRole('button', { name: 'Remove authenticator app' });
	await waitFor(() => expect(document.activeElement).toBe(removeButton));
});

test('cancelling TOTP setup clears an earlier confirmation error and restores focus', async () => {
	const confirmTotp = vi.fn(() => {
		throw refusal('WRONG_TOTP_CODE', 'wrong code', Code.InvalidArgument);
	});
	await signedIn([], {
		enrolTotp: () => ({ otpauthUri: OTPAUTH_URI }),
		confirmTotp
	});

	render(TotpPanel);
	await press('Set up an authenticator app');
	await screen.findByText('Scan this with your authenticator app, then enter the code it shows.');

	await type('Current password', 'secret');
	await type('Code from the app', '000000');
	await submit(document.body);
	expect(await screen.findByRole('alert')).toBeTruthy();

	await press('Cancel');
	const setupButton = await screen.findByRole('button', { name: 'Set up an authenticator app' });
	await waitFor(() => expect(document.activeElement).toBe(setupButton));
	expect(screen.queryByRole('alert')).toBeNull();
	expect(notice.text).toBeNull();
});

test('confirming TOTP with no recovery codes focuses the remove button', async () => {
	let totpOn = false;
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, permissions: [], totpOn }),
		enrolTotp: () => ({ otpauthUri: OTPAUTH_URI }),
		confirmTotp: () => {
			totpOn = true;
			return { recoveryCodes: [] };
		}
	});

	render(TotpPanel);
	await press('Set up an authenticator app');
	await screen.findByText('Scan this with your authenticator app, then enter the code it shows.');

	await type('Current password', 'secret');
	await type('Code from the app', '123456');
	await submit(document.body);

	await waitFor(() => expect(notice.text).toBe('Your authenticator app is on.'));
	const removeButton = await screen.findByRole('button', { name: 'Remove authenticator app' });
	await waitFor(() => expect(document.activeElement).toBe(removeButton));
});

test('dismissing recovery codes when TOTP turned off focuses the setup button', async () => {
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, permissions: [], totpOn: false }),
		enrolTotp: () => ({ otpauthUri: OTPAUTH_URI }),
		confirmTotp: () => ({ recoveryCodes: ['aaaa-bbbb'] })
	});

	render(TotpPanel);
	await press('Set up an authenticator app');
	await screen.findByText('Scan this with your authenticator app, then enter the code it shows.');

	await type('Current password', 'secret');
	await type('Code from the app', '123456');
	await submit(document.body);
	await screen.findByRole('button', { name: 'I saved them' });
	await screen.findByText('Off');

	await press('I saved them');

	const setupButton = await screen.findByRole('button', { name: 'Set up an authenticator app' });
	await waitFor(() => expect(document.activeElement).toBe(setupButton));
});

test('copying recovery codes shares Frame status region without clearing the notice', async () => {
	vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
	let totpOn = false;
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, permissions: [], totpOn }),
		enrolTotp: () => ({ otpauthUri: OTPAUTH_URI }),
		confirmTotp: () => {
			totpOn = true;
			return { recoveryCodes: ['aaaa-bbbb', 'cccc-dddd'] };
		}
	});

	render(Frame, { children: frameBody });
	render(TotpPanel);
	await press('Set up an authenticator app');
	await screen.findByText('Scan this with your authenticator app, then enter the code it shows.');

	await type('Current password', 'secret');
	await type('Code from the app', '123456');
	await submit(document.body);
	await screen.findByRole('button', { name: 'Copy all' });

	expect(screen.getAllByRole('status')).toHaveLength(1);
	const status = screen.getByRole('status');
	expect(status.textContent).toBe('Your authenticator app is on.');

	await press('Copy all');
	await waitFor(() => expect(status.textContent).toBe('Recovery codes copied.'));
	expect(notice.text).toBe('Your authenticator app is on.');
});
