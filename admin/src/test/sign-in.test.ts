import { Code, ConnectError } from '@connectrpc/connect';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { createRawSnippet, mount, unmount } from 'svelte';
import { expect, test, vi } from 'vitest';
import { api } from '#lib/api/client.ts';
import Frame from '#lib/components/Frame.svelte';
import PageHead from '#lib/components/PageHead.svelte';
import { notice } from '#lib/state/notice.svelte.ts';
import { session } from '#lib/state/session.svelte.ts';
import { ME, passkey, pending, sent, serve, signedIn, unavailable } from './backend.ts';
import { press, submit, type } from './page.ts';

const children = createRawSnippet(() => ({ render: () => '<p>Inside</p>' }));

function open() {
	return render(Frame, { children });
}

function insideMain() {
	return within(screen.getByRole('main'));
}

async function signedOut(backend: Parameters<typeof serve>[0]) {
	serve(backend);
	await session.restore();
	open();
}

test('nothing inside shows before signing in', async () => {
	await signedOut({});
	expect(screen.queryByText('Inside')).toBeNull();
	expect(screen.getByRole('heading', { name: 'Sign in' })).toBeTruthy();
});

test('a password and an authenticator code sign in', async () => {
	const signIn = vi.fn(() => ({ sessionToken: 'fresh', passwordMustChange: false }));
	await signedOut({ signIn, whoAmI: () => ({ publicId: ME }) });
	await type('Email', ' ada@example.com ');
	await type('Password', 'correct horse battery');
	await type(/^Authenticator or recovery code/, '123456');
	await submit(document.body);
	expect(await screen.findByText('Inside')).toBeTruthy();
	expect(sent(signIn)).toMatchObject({
		email: 'ada@example.com',
		password: 'correct horse battery',
		secondFactor: { case: 'totpCode', value: '123456' }
	});
	expect(sessionStorage.getItem('serialmint-admin-session')).toBe('fresh');
});

test('a refused sign-in keeps the password and clears the code', async () => {
	await signedOut({
		signIn: () => {
			throw new ConnectError('wrong email, password or code', Code.Unauthenticated);
		}
	});
	await type('Email', 'ada@example.com');
	await type('Password', 'correct horse battery');
	await type(/^Authenticator or recovery code/, '123456');
	await submit(document.body);
	expect((await insideMain().findByRole('alert')).textContent).toBe(
		'Wrong email, password or code.'
	);
	expect((screen.getByLabelText('Password') as HTMLInputElement).value).toBe(
		'correct horse battery'
	);
	expect((screen.getByLabelText(/^Authenticator or recovery code/) as HTMLInputElement).value).toBe(
		''
	);
	expect(sessionStorage.length).toBe(0);
});

test('an unavailable API during sign-in keeps the password and clears the code', async () => {
	await signedOut({ signIn: unavailable });
	await type('Email', 'ada@example.com');
	await type('Password', 'correct horse battery');
	await type(/^Authenticator or recovery code/, '123456');
	await submit(document.body);
	expect((await insideMain().findByRole('alert')).textContent).toContain('unavailable');
	expect((screen.getByLabelText('Password') as HTMLInputElement).value).toBe(
		'correct horse battery'
	);
	expect((screen.getByLabelText(/^Authenticator or recovery code/) as HTMLInputElement).value).toBe(
		''
	);
	expect(sessionStorage.length).toBe(0);
});

test('a passkey signs in without a password', async () => {
	passkey();
	const finish = vi.fn(() => ({ sessionToken: 'fresh' }));
	await signedOut({
		beginPasskeySignIn: () => ({ relyingPartyId: 'localhost', timeoutMilliseconds: 1000 }),
		finishPasskeySignIn: finish,
		whoAmI: () => ({ publicId: ME })
	});
	await press('Sign in with a passkey');
	expect(await screen.findByText('Inside')).toBeTruthy();
	expect(finish).toHaveBeenCalledOnce();
});

test('a dismissed passkey prompt keeps the admin signed out and keeps inputs', async () => {
	const { get } = passkey();
	get.mockRejectedValueOnce(new DOMException('', 'NotAllowedError'));
	await signedOut({ beginPasskeySignIn: () => ({}) });
	await type('Password', 'correct horse battery');
	await type(/^Authenticator or recovery code/, '123456');
	await press('Sign in with a passkey');
	expect((await insideMain().findByRole('alert')).textContent).toContain('dismissed');
	expect(session.status).toBe('signed-out');
	expect((screen.getByLabelText('Password') as HTMLInputElement).value).toBe(
		'correct horse battery'
	);
	expect((screen.getByLabelText(/^Authenticator or recovery code/) as HTMLInputElement).value).toBe(
		'123456'
	);
});

test('a password someone else set must be changed before anything else', async () => {
	let mustChange = true;
	const changePassword = vi.fn(() => {
		mustChange = false;
		return {};
	});
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, passwordMustChange: mustChange }),
		changePassword
	});
	open();
	expect(screen.queryByText('Inside')).toBeNull();
	await type('Current password', 'given');
	await type('New password', 'short');
	await type('New password again', 'short');
	await submit(document.body);
	const nextInput = screen.getByLabelText('New password');
	expect(nextInput.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(nextInput);
	const nextDescribed = (nextInput.getAttribute('aria-describedby') ?? '')
		.split(' ')
		.map((id) => document.getElementById(id)?.textContent ?? '')
		.join(' ');
	expect(nextDescribed).toContain('at least 15 characters');
	await type('New password', 'a long new password');
	await type('New password again', 'another new password');
	await submit(document.body);
	const againInput = screen.getByLabelText('New password again');
	expect(againInput.getAttribute('aria-invalid')).toBe('true');
	expect(document.activeElement).toBe(againInput);
	const againErrorId = againInput.getAttribute('aria-describedby');
	expect(document.getElementById(againErrorId ?? '')?.textContent).toContain('different');
	expect(changePassword).not.toHaveBeenCalled();
	await type('New password again', 'a long new password');
	await submit(document.body);
	expect(await screen.findByText('Inside')).toBeTruthy();
});

test('the menu holds only what the admin may see', async () => {
	await signedIn(['ListKeysets', 'RotateKeyset']);
	open();
	const links = screen.getAllByRole('link').map((link) => link.textContent?.trim());
	expect(links).toEqual(['Skip to content', 'Dashboard', 'Keysets', 'Account']);
});

test('a session the server ended goes back to signing in', async () => {
	await signedIn([], {
		listPasskeys: () => {
			throw new ConnectError('no session', Code.Unauthenticated);
		}
	});
	open();
	await expect(api().listPasskeys({})).rejects.toThrow();
	expect(await screen.findByText('Your session has ended. Sign in again.')).toBeTruthy();
	expect(sessionStorage.length).toBe(0);
});

test('an unreachable API keeps the session and offers a retry', async () => {
	let down = true;
	await signedIn([], { whoAmI: () => (down ? unavailable() : { publicId: ME }) });
	open();
	expect(insideMain().getByRole('alert').textContent).toContain('unavailable');
	expect(sessionStorage.length).toBe(1);
	down = false;
	await press('Try again');
	expect(await screen.findByText('Inside')).toBeTruthy();
});

test('signing out ends the session on the server too', async () => {
	const signOut = vi.fn(() => ({}));
	await signedIn([], { signOut });
	open();
	await press('Sign out');
	expect(await screen.findByRole('heading', { name: 'Sign in' })).toBeTruthy();
	expect(signOut).toHaveBeenCalledOnce();
	expect(sessionStorage.length).toBe(0);
});

test('a failed sign-out does not pretend the session is over', async () => {
	await signedIn([], { signOut: unavailable });
	open();
	await press('Sign out');
	const told = await insideMain().findByText(/You are still signed in/);
	expect(told.closest('.banner')?.classList.contains('bad')).toBe(true);
	expect(session.status).toBe('signed-in');
});

test('a failed sign-out is also told before a new password is chosen', async () => {
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, passwordMustChange: true }),
		signOut: unavailable
	});
	open();
	await press('Sign out');
	expect(await insideMain().findByText(/You are still signed in/)).toBeTruthy();
});

test('signing out of a session that already ended never says it is still open', async () => {
	await signedIn([], {
		signOut: () => {
			throw new ConnectError('no session', Code.Unauthenticated);
		}
	});
	open();
	await press('Sign out');
	expect(await screen.findByText('Your session has ended. Sign in again.')).toBeTruthy();
	expect(notice.told).toBeNull();
});

test('what one admin was told is gone when the session ends', async () => {
	await signedIn([]);
	notice.show('Melt 7 is settled.');
	session.end(null);
	expect(notice.told).toBeNull();
});

test('a changed password is never reported as unchanged', async () => {
	let down = false;
	await signedIn([], {
		whoAmI: () => (down ? unavailable() : { publicId: ME, passwordMustChange: true }),
		changePassword: () => {
			down = true;
			return {};
		}
	});
	open();
	await type('Current password', 'given');
	await type('New password', 'a long new password');
	await type('New password again', 'a long new password');
	await submit(document.body);
	expect((await insideMain().findByRole('alert')).textContent).toContain(
		'Your password is changed.'
	);
});

test('the opening and sign-in views each replace the last page title', async () => {
	document.title = 'Dashboard · serialmint admin';
	serve({ whoAmI: pending });
	sessionStorage.setItem('serialmint-admin-session', 'stored');
	void session.restore();
	open();
	expect(document.title).toBe('Opening · serialmint admin');

	session.end(null);
	expect(await screen.findByRole('heading', { level: 1, name: 'Sign in' })).toBeTruthy();
	expect(document.title).toBe('Sign in · serialmint admin');
});

test('a signed-in page replaces the opening title with its own', async () => {
	const dashboard = createRawSnippet(() => ({
		render: () => '<div></div>',
		setup: (target) => {
			const head = mount(PageHead, { target, props: { title: 'Dashboard', about: 'The mint.' } });
			return () => void unmount(head);
		}
	}));
	serve({ whoAmI: pending });
	sessionStorage.setItem('serialmint-admin-session', 'stored');
	void session.restore();
	render(Frame, { children: dashboard });
	expect(document.title).toBe('Opening · serialmint admin');

	await signedIn([]);
	expect(await screen.findByRole('heading', { level: 1, name: 'Dashboard' })).toBeTruthy();
	expect(document.title).toBe('Dashboard · serialmint admin');
});

test('the password-change wall sets its own page title', async () => {
	await signedIn([], { whoAmI: () => ({ publicId: ME, passwordMustChange: true }) });
	open();
	expect(screen.getByRole('heading', { level: 1, name: 'Choose a new password' })).toBeTruthy();
	expect(document.title).toBe('Choose a new password · serialmint admin');
});

test('the unreachable view shows a main heading and page title', async () => {
	document.title = 'Dashboard · serialmint admin';
	await signedIn([], { whoAmI: unavailable });
	open();
	expect(screen.getByRole('heading', { level: 1, name: 'Admin unavailable' })).toBeTruthy();
	expect(insideMain().getByRole('alert').textContent).toContain('unavailable');
	expect(document.title).toBe('Admin unavailable · serialmint admin');
});

test('SignIn exposes a concise label and aria-describedby hint for the code input', async () => {
	await signedOut({});
	const codeInput = screen.getByLabelText('Authenticator or recovery code');
	const hintId = codeInput.getAttribute('aria-describedby');
	expect(hintId).toBeTruthy();
	expect(document.getElementById(hintId ?? '')?.textContent).toBe(
		'Leave it empty if you have no authenticator app set up.'
	);
});

test('SignIn keeps focus on password submit with aria-disabled and ignores repeats', async () => {
	passkey();
	let fail: (error: unknown) => void = () => {};
	const signIn = vi.fn(
		() =>
			new Promise<never>((_, reject) => {
				fail = reject;
			})
	);
	await signedOut({ signIn });
	await type('Email', 'ada@example.com');
	await type('Password', 'correct horse battery');

	const submitButton = screen.getByRole('button', {
		name: 'Sign in with password'
	}) as HTMLButtonElement;
	const passkeyButton = screen.getByRole('button', {
		name: 'Sign in with a passkey'
	}) as HTMLButtonElement;
	submitButton.focus();
	await submit(document.body);
	expect(submitButton.disabled).toBe(false);
	expect(submitButton.getAttribute('aria-disabled')).toBe('true');
	expect(passkeyButton.disabled).toBe(false);
	expect(passkeyButton.getAttribute('aria-disabled')).toBe('true');
	expect(document.activeElement).toBe(submitButton);

	await fireEvent.click(submitButton);
	await submit(document.body);
	expect(signIn).toHaveBeenCalledOnce();

	fail(new ConnectError('wrong email, password or code', Code.Unauthenticated));
	expect((await insideMain().findByRole('alert')).textContent).toBe(
		'Wrong email, password or code.'
	);
	expect(submitButton.getAttribute('aria-disabled')).toBeNull();
	expect(passkeyButton.getAttribute('aria-disabled')).toBeNull();
	expect(document.activeElement).toBe(submitButton);
});

test('SignIn keeps focus on passkey button with aria-disabled and ignores repeats', async () => {
	passkey();
	let fail: (error: unknown) => void = () => {};
	const signIn = vi.fn(() => ({ sessionToken: 'fresh' }));
	const beginPasskeySignIn = vi.fn(
		() =>
			new Promise<never>((_, reject) => {
				fail = reject;
			})
	);
	await signedOut({ beginPasskeySignIn, signIn });

	const form = document.querySelector('form') as HTMLFormElement;
	const passkeyButton = screen.getByRole('button', {
		name: 'Sign in with a passkey'
	}) as HTMLButtonElement;
	const submitButton = screen.getByRole('button', {
		name: 'Sign in with password'
	}) as HTMLButtonElement;
	expect(form.noValidate).toBe(false);

	passkeyButton.focus();
	await fireEvent.click(passkeyButton);
	expect(passkeyButton.disabled).toBe(false);
	expect(passkeyButton.getAttribute('aria-disabled')).toBe('true');
	expect(submitButton.getAttribute('aria-disabled')).toBe('true');
	expect(form.noValidate).toBe(true);
	expect(document.activeElement).toBe(passkeyButton);

	await fireEvent.click(passkeyButton);
	const blockedClick = new MouseEvent('click', { bubbles: true, cancelable: true });
	submitButton.dispatchEvent(blockedClick);
	expect(blockedClick.defaultPrevented).toBe(true);
	expect(beginPasskeySignIn).toHaveBeenCalledOnce();
	expect(signIn).not.toHaveBeenCalled();

	fail(new ConnectError('unavailable', Code.Unavailable));
	expect((await insideMain().findByRole('alert')).textContent).toContain('unavailable');
	expect(passkeyButton.getAttribute('aria-disabled')).toBeNull();
	expect(submitButton.getAttribute('aria-disabled')).toBeNull();
	expect(form.noValidate).toBe(false);
	expect(document.activeElement).toBe(passkeyButton);
});

test('SignIn disables the passkey button natively when passkeys are unsupported', async () => {
	vi.stubGlobal('PublicKeyCredential', undefined);
	let fail: (error: unknown) => void = () => {};
	const signIn = vi.fn(
		() =>
			new Promise<never>((_, reject) => {
				fail = reject;
			})
	);
	await signedOut({ signIn });
	const passkeyButton = screen.getByRole('button', {
		name: 'Sign in with a passkey'
	}) as HTMLButtonElement;
	expect(passkeyButton.disabled).toBe(true);
	expect(passkeyButton.getAttribute('aria-disabled')).toBeNull();

	await type('Email', 'ada@example.com');
	await type('Password', 'correct horse battery');
	await submit(document.body);
	await waitFor(() => expect(signIn).toHaveBeenCalledOnce());
	expect(passkeyButton.disabled).toBe(true);
	expect(passkeyButton.getAttribute('aria-disabled')).toBeNull();

	fail(new ConnectError('unavailable', Code.Unavailable));
	expect((await insideMain().findByRole('alert')).textContent).toContain('unavailable');
	expect(passkeyButton.disabled).toBe(true);
	expect(passkeyButton.getAttribute('aria-disabled')).toBeNull();
});
