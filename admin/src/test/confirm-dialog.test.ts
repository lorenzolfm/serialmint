import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import type { Snippet } from 'svelte';
import { expect, onTestFinished, test, vi } from 'vitest';
import { Code } from '@connectrpc/connect';
import type { Proof } from '#lib/api/webauthn.ts';
import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
import { passkey, refusal, signedIn } from './backend.ts';
import { dialog, press, submit, type } from './page.ts';

const effect = createRawSnippet(() => ({ render: () => '<p>It does this.</p>' }));

type StepUp = 'none' | 'passkey' | 'password' | 'passkey-or-password';

interface Options {
	validate?: () => boolean;
	children?: Snippet;
}

function ask(stepUp: StepUp, options: Options = {}) {
	const onconfirm = vi.fn((proof?: Proof) => {
		void proof;
		return Promise.resolve();
	});
	const onclose = vi.fn();
	render(ConfirmDialog, {
		title: 'Sure?',
		confirmLabel: 'Do it',
		...(stepUp === 'none' ? { stepUp, onconfirm } : { stepUp, onconfirm }),
		validate: options.validate,
		children: options.children,
		effect,
		onclose
	});
	return { onconfirm, onclose };
}

test('the dialog says the effect and does nothing until it is confirmed', async () => {
	const { onconfirm, onclose } = ask('none');
	expect(dialog().textContent).toContain('It does this.');
	await press('Cancel');
	expect(onclose).toHaveBeenCalledOnce();
	expect(onconfirm).not.toHaveBeenCalled();
});

test('a passkey step-up runs first and its proof goes with the action', async () => {
	await signedIn([]);
	const { get } = passkey();
	const { onconfirm } = ask('passkey');
	await submit();
	await waitFor(() => expect(onconfirm).toHaveBeenCalledOnce());
	expect(get).toHaveBeenCalledOnce();
	expect(onconfirm.mock.calls[0]?.[0]?.by?.case).toBe('passkey');
});

test('a passkey step-up has no password way around it', () => {
	ask('passkey');
	expect(screen.queryByLabelText('Current password')).toBeNull();
	expect(screen.queryByRole('button', { name: /password/ })).toBeNull();
});

test('a dismissed step-up stops the action and says so', async () => {
	await signedIn([]);
	passkey().get.mockRejectedValueOnce(new DOMException('', 'NotAllowedError'));
	const { onconfirm } = ask('passkey');
	await submit();
	expect((await screen.findByRole('alert')).textContent).toContain('Nothing was changed');
	expect(onconfirm).not.toHaveBeenCalled();
});

test('an admin with no passkey is told where to add one', async () => {
	await signedIn([], {
		beginPasskeyStepUp: () => {
			throw refusal('NO_LIVE_PASSKEY', 'no live passkey', Code.FailedPrecondition);
		}
	});
	passkey();
	const { onconfirm } = ask('passkey');
	await submit();
	expect((await screen.findByRole('alert')).textContent).toContain('Add one under Account');
	expect(onconfirm).not.toHaveBeenCalled();
});

test('account actions also take the password with a second factor', async () => {
	const { onconfirm } = ask('passkey-or-password');
	await press('Use your password instead');
	await type('Current password', 'secret');
	await type('Authenticator or recovery code', '654321');
	await submit();
	await waitFor(() => expect(onconfirm).toHaveBeenCalledOnce());
	expect(onconfirm.mock.calls[0]?.[0]?.by).toEqual({
		case: 'password',
		value: { password: 'secret', secondFactor: { case: 'totpCode', value: '654321' } }
	});
	expect((screen.getByLabelText('Current password') as HTMLInputElement).value).toBe('');
});

test('invalid input stops before passkey step-up and focuses the first invalid field', async () => {
	await signedIn([]);
	const { get } = passkey();
	const fields = createRawSnippet(() => ({
		render: () =>
			'<div><input aria-label="First" /><input aria-label="Second" aria-invalid="true" /></div>'
	}));
	const validate = vi.fn(() => false);
	const { onconfirm } = ask('passkey', { validate, children: fields });
	expect(screen.getByRole('button', { name: 'Do it with passkey' })).toHaveProperty(
		'disabled',
		false
	);
	await submit();
	expect(validate).toHaveBeenCalledOnce();
	expect(get).not.toHaveBeenCalled();
	expect(onconfirm).not.toHaveBeenCalled();
	expect(document.activeElement).toBe(screen.getByLabelText('Second'));
});

test('password step-up shows an inline error when the current password is empty', async () => {
	const { onconfirm } = ask('password');
	await submit();
	expect(onconfirm).not.toHaveBeenCalled();
	const password = screen.getByLabelText('Current password');
	expect(password.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(password);
	const describedBy = password.getAttribute('aria-describedby');
	expect(describedBy).toBeTruthy();
	expect(document.getElementById(describedBy ?? '')?.textContent).toBe(
		'Enter your current password.'
	);
	await type('Current password', 'secret');
	expect(password.getAttribute('aria-invalid')).toBeNull();
	expect(password.getAttribute('aria-describedby')).toBeNull();
});

test('while it works, it takes neither a second confirm nor a cancel', async () => {
	const { onconfirm, onclose } = ask('none');
	onconfirm.mockReturnValueOnce(new Promise(() => {}));
	await submit();
	await submit();
	expect(onconfirm).toHaveBeenCalledOnce();
	expect(screen.getByRole('button', { name: 'Cancel' })).toHaveProperty('disabled', true);
	dialog().dispatchEvent(new Event('cancel', { cancelable: true }));
	expect(onclose).not.toHaveBeenCalled();
});

test('a dialog the browser closes while it works opens again with the reason', async () => {
	const { onconfirm, onclose } = ask('none');
	let fail: (error: unknown) => void = () => {};
	onconfirm.mockReturnValueOnce(new Promise((_, reject) => (fail = reject)));
	await submit();
	(dialog() as HTMLDialogElement).close();
	await waitFor(() => expect(dialog()).toHaveProperty('open', true));
	expect(onclose).not.toHaveBeenCalled();
	fail(refusal('NO_CRON', 'key: the scheduler runs no cron of that key', Code.NotFound));
	expect((await screen.findByRole('alert')).textContent).toBe(
		'The scheduler does not run a cron with that key. Reload Crons to see the available jobs.'
	);
	(dialog() as HTMLDialogElement).close();
	await waitFor(() => expect(onclose).toHaveBeenCalledOnce());
});

test('a failed action stays open with the reason', async () => {
	const { onconfirm, onclose } = ask('none');
	onconfirm.mockRejectedValueOnce(
		refusal(
			'ACTIVE_KEYSET_CHANGED',
			'expected_active_keyset_id: the active keyset has already changed',
			Code.FailedPrecondition
		)
	);
	await submit();
	const alert = (await screen.findByRole('alert')).textContent;
	expect(alert).toBe(
		'The keyset you chose to rotate is no longer the active one. ' +
			'Reload Keysets to check the current active keyset before trying again.'
	);
	expect(alert).not.toContain('Expected_active_keyset_id');
	expect(onclose).not.toHaveBeenCalled();
});

function mountWithOpener(focusOpener = true) {
	const main = document.createElement('main');
	main.id = 'main';
	main.tabIndex = -1;
	const opener = document.createElement('button');
	opener.type = 'button';
	opener.textContent = 'Open';
	main.append(opener);
	document.body.append(main);
	onTestFinished(() => main.remove());

	if (focusOpener) opener.focus();
	else document.body.focus();

	let unmount = () => {};
	const onconfirm = vi.fn(() => {
		unmount();
		return Promise.resolve();
	});
	const onclose = vi.fn(() => {
		unmount();
	});
	const rendered = render(ConfirmDialog, {
		title: 'Sure?',
		confirmLabel: 'Do it',
		stepUp: 'none',
		effect,
		onconfirm,
		onclose
	});
	unmount = rendered.unmount;
	const modal = dialog() as HTMLDialogElement;
	return { main, opener, modal, onconfirm, onclose, unmount };
}

test('clicking cancel closes the dialog and returns focus to the opener', async () => {
	const { opener, modal, onclose } = mountWithOpener();
	await press('Cancel');
	await waitFor(() => expect(onclose).toHaveBeenCalledOnce());
	expect(modal.open).toBe(false);
	expect(document.activeElement).toBe(opener);
});

test('pressing escape closes the dialog and returns focus to the opener', async () => {
	const { opener, modal, onclose } = mountWithOpener();
	modal.dispatchEvent(new Event('cancel', { cancelable: true }));
	await waitFor(() => expect(onclose).toHaveBeenCalledOnce());
	expect(modal.open).toBe(false);
	expect(document.activeElement).toBe(opener);
});

test('confirming closes the dialog without calling onclose and returns focus', async () => {
	const { opener, modal, onconfirm, onclose } = mountWithOpener();
	await submit();
	await waitFor(() => expect(onconfirm).toHaveBeenCalledOnce());
	expect(modal.open).toBe(false);
	expect(onclose).not.toHaveBeenCalled();
	expect(document.activeElement).toBe(opener);
});

test('focus falls back to #main when the opener is removed before unmount', async () => {
	const { main, opener, modal, onconfirm, onclose } = mountWithOpener();
	opener.remove();
	await submit();
	await waitFor(() => expect(onconfirm).toHaveBeenCalledOnce());
	expect(modal.open).toBe(false);
	expect(onclose).not.toHaveBeenCalled();
	expect(document.activeElement).toBe(main);
});

test('focus falls back to #main when the opener is disabled before unmount', async () => {
	const { main, opener, modal, onclose } = mountWithOpener();
	opener.disabled = true;
	await press('Cancel');
	await waitFor(() => expect(onclose).toHaveBeenCalledOnce());
	expect(modal.open).toBe(false);
	expect(document.activeElement).toBe(main);
});

test('focus falls back to #main when nothing was focused before opening', async () => {
	const { main, modal, onclose } = mountWithOpener(false);
	await press('Cancel');
	await waitFor(() => expect(onclose).toHaveBeenCalledOnce());
	expect(modal.open).toBe(false);
	expect(document.activeElement).toBe(main);
});

function confirmWithRefresh() {
	const mounted = mountWithOpener();
	let refreshed = () => {};
	mounted.onconfirm.mockImplementationOnce(() => {
		mounted.unmount();
		return new Promise((resolve) => (refreshed = resolve));
	});
	return { ...mounted, refreshed: () => refreshed() };
}

test('focus falls back to #main when the refresh after a confirm removes the opener', async () => {
	const { main, opener, refreshed } = confirmWithRefresh();
	await submit();
	expect(document.activeElement).toBe(opener);
	opener.remove();
	refreshed();
	await waitFor(() => expect(document.activeElement).toBe(main));
});

test('focus falls back to #main when the refresh after a confirm disables the opener', async () => {
	const { main, opener, refreshed } = confirmWithRefresh();
	await submit();
	expect(document.activeElement).toBe(opener);
	opener.disabled = true;
	refreshed();
	await waitFor(() => expect(document.activeElement).toBe(main));
});

test('focus moved during the refresh after a confirm stays where it is', async () => {
	const { main, opener, refreshed } = confirmWithRefresh();
	const elsewhere = document.createElement('button');
	main.append(elsewhere);
	await submit();
	elsewhere.focus();
	opener.remove();
	refreshed();
	await new Promise((resolve) => setTimeout(resolve));
	expect(document.activeElement).toBe(elsewhere);
});

test('password step-up exposes a concise label and aria-describedby hint for the code', () => {
	ask('password');
	const codeInput = screen.getByLabelText('Authenticator or recovery code');
	const hintId = codeInput.getAttribute('aria-describedby');
	expect(hintId).toBeTruthy();
	expect(document.getElementById(hintId ?? '')?.textContent).toBe(
		'Leave it empty if you have no authenticator app set up.'
	);
});

test('confirm button uses aria-disabled while busy and retains focus on error', async () => {
	const { onconfirm } = ask('none');
	let fail: (error: unknown) => void = () => {};
	onconfirm.mockReturnValueOnce(
		new Promise((_, reject) => {
			fail = reject;
		})
	);
	const button = screen.getByRole('button', { name: 'Do it' }) as HTMLButtonElement;
	button.focus();
	await submit();
	expect(button.disabled).toBe(false);
	expect(button.getAttribute('aria-disabled')).toBe('true');
	expect(document.activeElement).toBe(button);

	await fireEvent.click(button);
	await submit();
	expect(onconfirm).toHaveBeenCalledOnce();

	fail(refusal('NO_CRON', 'key: the scheduler runs no cron of that key', Code.NotFound));
	expect(await screen.findByRole('alert')).toBeTruthy();
	expect(button.getAttribute('aria-disabled')).toBeNull();
	expect(document.activeElement).toBe(button);
});
