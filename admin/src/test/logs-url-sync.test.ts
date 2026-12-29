import { Code } from '@connectrpc/connect';
import { goto } from '$app/navigation';
import { render, screen, waitFor } from '@testing-library/svelte';
import { createSubscriber } from 'svelte/reactivity';
import { beforeEach, expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import { short } from '#lib/format.ts';
import Admins from '../routes/admins/+page.svelte';
import Logs from '../routes/logs/+page.svelte';
import { ME, OTHER, at, passkey, refusal, sent, signedIn, unavailable } from './backend.ts';
import { choose, dialog, press, submit, tick, type } from './page.ts';

const nav = vi.hoisted(() => {
	let current = new URL('http://localhost/logs');
	let notify: (() => void) | undefined;
	return {
		get current() {
			return current;
		},
		setNotify(fn: (() => void) | undefined) {
			notify = fn;
		},
		set(href: string) {
			current = new URL(href, 'http://localhost');
			notify?.();
		}
	};
});

const subscribe = createSubscriber((update) => {
	nav.setNotify(update);
	return () => nav.setNotify(undefined);
});

vi.mock('$app/state', () => ({
	page: {
		get url() {
			subscribe();
			return nav.current;
		}
	}
}));

beforeEach(() => {
	nav.set('/logs');
	vi.mocked(goto).mockReset().mockResolvedValue(undefined);
});

test('logs initialize controls and query from URL search parameters', async () => {
	nav.set(
		`/logs?method=GrantPermission&admin=${OTHER}&result=failed` +
			'&from=2026-12-24T00:00&to=2026-12-24T12:00&changesOnly=false'
	);
	const listAdminLogs = vi.fn(() => ({ logs: [] }));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);

	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));
	expect((screen.getByLabelText('Method') as HTMLSelectElement).value).toBe('GrantPermission');
	expect((screen.getByLabelText('Admin ID') as HTMLInputElement).value).toBe(OTHER);
	expect((screen.getByLabelText('Result') as HTMLSelectElement).value).toBe('failed');
	expect((screen.getByLabelText('From (UTC)') as HTMLInputElement).value).toBe('2026-12-24T00:00');
	expect((screen.getByLabelText('To (UTC)') as HTMLInputElement).value).toBe('2026-12-24T12:00');
	expect((screen.getByLabelText('Only changes, not reads') as HTMLInputElement).checked).toBe(
		false
	);
	expect(screen.queryByRole('status')).toBeNull();
	expect(sent(listAdminLogs, 0)).toMatchObject({
		methods: [methodPath('GrantPermission')],
		adminPublicId: OTHER,
		from: at('2026-12-24T00:00:00Z'),
		to: at('2026-12-24T12:00:00Z'),
		mutationsOnly: false
	});
});

test('logs sync URL on Search and Clear and react to Back and Forward navigation', async () => {
	const listAdminLogs = vi.fn(() => ({ logs: [] }));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));

	await choose('Method', 'SetControls');
	await type('Admin ID', OTHER);
	await choose('Result', 'ok');
	await press('Search');

	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(2));
	expect(goto).toHaveBeenLastCalledWith(`/logs?method=SetControls&admin=${OTHER}&result=ok`, {
		reset: false
	});

	await press('Clear');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(3));
	expect(goto).toHaveBeenLastCalledWith('/logs', { reset: false });
	expect((screen.getByLabelText('Method') as HTMLSelectElement).value).toBe('');

	nav.set(`/logs?method=RotateKeyset&admin=${ME}`);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(4));
	expect((screen.getByLabelText('Method') as HTMLSelectElement).value).toBe('RotateKeyset');
	expect((screen.getByLabelText('Admin ID') as HTMLInputElement).value).toBe(ME);
	expect(sent(listAdminLogs, 3)).toMatchObject({
		methods: [methodPath('RotateKeyset')],
		adminPublicId: ME
	});
});

test('editing filters shows drift banner, guards Load more, and Discard skips RPC', async () => {
	const listAdminLogs = vi.fn(() => ({
		logs: [{ id: 10n, method: methodPath('SetControls'), responseCode: 0 }],
		nextBefore: 10n
	}));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await screen.findByText('OK');
	expect(screen.queryByRole('status')).toBeNull();
	expect(screen.getByRole('button', { name: 'Load more' })).toHaveProperty('disabled', false);

	await choose('Result', 'failed');
	const banner = screen.getByRole('status');
	expect(banner.textContent).toContain('Filter changes are not applied yet.');
	expect(screen.getByRole('button', { name: 'Load more' })).toHaveProperty('disabled', true);
	expect(screen.getByText('Apply or discard filter changes to load more rows.')).toBeTruthy();

	await press('Discard', banner);
	expect(screen.queryByRole('status')).toBeNull();
	expect((screen.getByLabelText('Result') as HTMLSelectElement).value).toBe('any');
	expect(screen.getByRole('button', { name: 'Load more' })).toHaveProperty('disabled', false);
	expect(listAdminLogs).toHaveBeenCalledTimes(1);

	await choose('Result', 'ok');
	await press('Apply changes');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(2));
	expect(screen.queryByRole('status')).toBeNull();
	expect(sent(listAdminLogs, 1)).toMatchObject({ responseCodes: [0] });
});

test('Search shows Searching state while loading and Refresh reloads applied query', async () => {
	let finish!: () => void;
	const listAdminLogs = vi.fn(
		() =>
			new Promise<{ logs: [] }>((resolve) => {
				finish = () => resolve({ logs: [] });
			})
	);
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);

	const searchingButton = screen.getByRole('button', { name: 'Searching…' });
	expect(searchingButton).toHaveProperty('disabled', true);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));
	finish();
	await waitFor(() =>
		expect(screen.getByRole('button', { name: 'Search' })).toHaveProperty('disabled', false)
	);

	await choose('Result', 'failed');
	expect(screen.getByRole('status')).toBeTruthy();
	await press('Refresh');
	expect(screen.getByRole('button', { name: 'Searching…' })).toHaveProperty('disabled', true);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(2));
	finish();
	await waitFor(() =>
		expect(screen.getByRole('button', { name: 'Search' })).toHaveProperty('disabled', false)
	);
	expect(sent(listAdminLogs, 1)).toMatchObject({ responseCodes: [] });
	expect((screen.getByLabelText('Result') as HTMLSelectElement).value).toBe('failed');
	expect(screen.getByRole('status')).toBeTruthy();
});

test('admins page links to View logs when permitted and persists activeOnly in URL', async () => {
	nav.set('/admins?activeOnly=false');
	const listAdmins = vi.fn(() => ({
		admins: [{ publicId: OTHER, email: 'b***@example.com' }]
	}));
	await signedIn(['ListAdmins', 'ListAdminLogs'], { listAdmins });
	render(Admins);

	await screen.findByText('b***@example.com');
	expect(sent(listAdmins, 0)).toMatchObject({ activeOnly: false });
	const onlyActive = screen.getByLabelText('Only active') as HTMLInputElement;
	expect(onlyActive.checked).toBe(false);

	const link = screen.getByRole('link', { name: `View logs for ${short(OTHER)}` });
	expect(link.getAttribute('href')).toBe(`/logs?admin=${encodeURIComponent(OTHER)}`);

	await tick('Only active');
	await waitFor(() => expect(listAdmins).toHaveBeenCalledTimes(2));
	expect(sent(listAdmins, 1)).toMatchObject({ activeOnly: true });
	expect(goto).toHaveBeenLastCalledWith('/admins', { reset: false });

	await tick('Only active');
	await waitFor(() => expect(listAdmins).toHaveBeenCalledTimes(3));
	expect(goto).toHaveBeenLastCalledWith('/admins?activeOnly=false', { reset: false });
});

test('admins page hides View logs link without ListAdminLogs permission', async () => {
	nav.set('/admins');
	await signedIn(['ListAdmins'], {
		listAdmins: () => ({ admins: [{ publicId: OTHER, email: 'b***@example.com' }] })
	});
	render(Admins);
	await screen.findByText('b***@example.com');
	expect(screen.queryByRole('link', { name: /View logs/ })).toBeNull();
});

test('logs ignore inverted URL time range instead of sending invalid RPC', async () => {
	nav.set('/logs?from=2026-12-25T12:00&to=2026-12-24T12:00');
	const listAdminLogs = vi.fn(() => ({ logs: [] }));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);

	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));
	expect((screen.getByLabelText('From (UTC)') as HTMLInputElement).value).toBe('');
	expect((screen.getByLabelText('To (UTC)') as HTMLInputElement).value).toBe('');
	expect(sent(listAdminLogs, 0)).not.toHaveProperty('from', expect.anything());
	expect(sent(listAdminLogs, 0)).not.toHaveProperty('to', expect.anything());
});

test('Discard keeps changesOnly preference after searching a read-only method', async () => {
	const listAdminLogs = vi.fn(() => ({ logs: [] }));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));

	await choose('Method', 'GetSolvency');
	await press('Search');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(2));

	await choose('Result', 'failed');
	await press('Discard', screen.getByRole('status'));

	await choose('Method', 'RotateKeyset');
	expect((screen.getByLabelText('Only changes, not reads') as HTMLInputElement).checked).toBe(true);
});

test('repeated Search and Clear with unchanged filters skip duplicate goto calls', async () => {
	const listAdminLogs = vi.fn(() => ({ logs: [] }));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));

	await press('Search');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(2));
	expect(goto).not.toHaveBeenCalled();

	await press('Clear');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(3));
	expect(goto).not.toHaveBeenCalled();
});

test('logs do not claim Discard enables Load more after a failed refresh', async () => {
	let fail = false;
	const listAdminLogs = vi.fn(() =>
		fail
			? unavailable()
			: { logs: [{ id: 10n, method: methodPath('SetControls'), responseCode: 0 }], nextBefore: 10n }
	);
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await screen.findByText('OK');

	fail = true;
	await press('Refresh');
	await screen.findByRole('alert');

	await choose('Result', 'failed');
	const loadMore = screen.getByRole<HTMLButtonElement>('button', { name: 'Load more' });
	expect(loadMore.disabled).toBe(false);
	expect(loadMore.getAttribute('aria-disabled')).toBe('true');
	expect(screen.queryByText('Apply or discard filter changes to load more rows.')).toBeNull();
});

test('logs handle goto rejection and remain syncable on subsequent URL navigation', async () => {
	vi.mocked(goto).mockRejectedValueOnce(new Error('cancelled'));
	const listAdminLogs = vi.fn(() => ({ logs: [] }));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));

	await choose('Method', 'SetControls');
	await press('Search');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(2));

	nav.set('/logs?method=SetControls');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(3));
});

const DEACTIVATED = 'c'.repeat(32);

function followGoto() {
	vi.mocked(goto).mockImplementation((href) => {
		nav.set(String(href));
		return Promise.resolve();
	});
}

test('Permissions button toggles panel open and closed and Close dismisses it', async () => {
	followGoto();
	nav.set('/admins');
	await signedIn(['ListAdmins', 'ListPermissions', 'GrantPermission', 'RevokePermission'], {
		listAdmins: () => ({
			admins: [{ publicId: OTHER, email: 'b***@example.com' }]
		}),
		listPermissions: () => ({
			permissions: [{ method: methodPath('ListKeysets'), granter: { case: 'host', value: {} } }]
		})
	});
	render(Admins);
	await screen.findByText('b***@example.com');

	const toggle = screen.getByRole('button', { name: `Permissions for ${short(OTHER)}` });
	expect(toggle.getAttribute('aria-pressed')).toBe('false');

	await press(`Permissions for ${short(OTHER)}`);
	await screen.findByText('ListKeysets');
	expect(nav.current.search).toBe(`?admin=${OTHER}`);
	expect(toggle.getAttribute('aria-pressed')).toBe('true');

	await press(`Permissions for ${short(OTHER)}`);
	await waitFor(() => expect(screen.queryByText('ListKeysets')).toBeNull());
	expect(nav.current.search).toBe('');
	expect(toggle.getAttribute('aria-pressed')).toBe('false');

	await press(`Permissions for ${short(OTHER)}`);
	await screen.findByText('ListKeysets');
	await press('Close');
	await waitFor(() => expect(screen.queryByText('ListKeysets')).toBeNull());
	expect(nav.current.search).toBe('');
	expect(toggle.getAttribute('aria-pressed')).toBe('false');
});

test('checking Only active clears deactivated selection and closes PermissionsPanel', async () => {
	followGoto();
	nav.set('/admins?activeOnly=false');
	const activeRow = { publicId: OTHER, email: 'b***@example.com' };
	const deactivatedRow = {
		publicId: DEACTIVATED,
		email: 'c***@example.com',
		deactivatedAt: at('2026-12-10T14:22:00Z')
	};
	await signedIn(['ListAdmins', 'ListPermissions', 'GrantPermission', 'RevokePermission'], {
		listAdmins: ({ activeOnly }) => ({
			admins: activeOnly ? [activeRow] : [activeRow, deactivatedRow]
		}),
		listPermissions: () => ({
			permissions: [{ method: methodPath('ListKeysets'), granter: { case: 'host', value: {} } }]
		})
	});
	render(Admins);
	await screen.findByText('c***@example.com');

	await press(`Permissions for ${short(DEACTIVATED)}`);
	await screen.findByText('ListKeysets');
	expect(nav.current.search).toBe(`?admin=${DEACTIVATED}&activeOnly=false`);
	expect(
		screen.getByText('This admin is deactivated. Permissions cannot be granted or revoked.')
	).toBeTruthy();
	expect(screen.queryByRole('button', { name: 'Grant a permission' })).toBeNull();
	expect(screen.queryByRole('button', { name: /^Revoke/ })).toBeNull();

	await tick('Only active');
	await waitFor(() => expect(screen.queryByText('ListKeysets')).toBeNull());
	expect(nav.current.search).toBe('');
	await waitFor(() => expect(screen.queryByText('c***@example.com')).toBeNull());
});

test('checking Only active preserves active admin selection', async () => {
	followGoto();
	nav.set(`/admins?admin=${OTHER}&activeOnly=false`);
	await signedIn(['ListAdmins', 'ListPermissions', 'GrantPermission', 'RevokePermission'], {
		listAdmins: () => ({
			admins: [{ publicId: OTHER, email: 'b***@example.com' }]
		}),
		listPermissions: () => ({
			permissions: [{ method: methodPath('ListKeysets'), granter: { case: 'host', value: {} } }]
		})
	});
	render(Admins);
	await screen.findByText('ListKeysets');

	await tick('Only active');
	await waitFor(() => expect(nav.current.search).toBe(`?admin=${OTHER}`));
	expect(screen.getByText('ListKeysets')).toBeTruthy();
	expect(screen.getByRole('button', { name: 'Grant a permission' })).toBeTruthy();
});

test('deep-linked NO_ACTIVE_ADMIN refreshes admins list and switches to read-only', async () => {
	passkey();
	followGoto();
	nav.set(`/admins?admin=${DEACTIVATED}`);
	const listAdmins = vi.fn(() => ({
		admins: [{ publicId: OTHER, email: 'b***@example.com' }]
	}));
	await signedIn(['ListAdmins', 'ListPermissions', 'GrantPermission', 'RevokePermission'], {
		listAdmins,
		listPermissions: () => ({
			permissions: [{ method: methodPath('SetControls'), granter: { case: 'host', value: {} } }]
		}),
		revokePermission: () => {
			throw refusal('NO_ACTIVE_ADMIN', 'not active', Code.NotFound);
		}
	});
	render(Admins);
	await screen.findByText('SetControls');
	expect(listAdmins).toHaveBeenCalledTimes(1);

	await press('Revoke SetControls');
	await submit(dialog());

	await waitFor(() => expect(listAdmins).toHaveBeenCalledTimes(2));
	expect(screen.queryByRole('dialog')).toBeNull();
	expect(
		screen.getByText('This admin is deactivated. Permissions cannot be granted or revoked.')
	).toBeTruthy();
	expect(screen.queryByRole('button', { name: 'Grant a permission' })).toBeNull();
	expect(screen.queryByRole('button', { name: /^Revoke/ })).toBeNull();
});

test('known deactivation survives stale admins rows when refresh fails', async () => {
	passkey();
	followGoto();
	nav.set('/admins?activeOnly=false');
	let failRefresh = false;
	const listAdmins = vi.fn(() => {
		if (failRefresh) unavailable();
		return {
			admins: [{ publicId: OTHER, email: 'b***@example.com' }]
		};
	});
	await signedIn(['ListAdmins', 'ListPermissions', 'GrantPermission', 'RevokePermission'], {
		listAdmins,
		listPermissions: () => ({
			permissions: [{ method: methodPath('SetControls'), granter: { case: 'host', value: {} } }]
		}),
		revokePermission: () => {
			throw refusal('NO_ACTIVE_ADMIN', 'not active', Code.NotFound);
		}
	});
	render(Admins);
	await screen.findByText('b***@example.com');

	await press(`Permissions for ${short(OTHER)}`);
	await screen.findByText('SetControls');

	failRefresh = true;
	await press('Revoke SetControls');
	await submit(dialog());

	await waitFor(() => expect(listAdmins).toHaveBeenCalledTimes(2));
	expect(
		screen.getByText('This admin is deactivated. Permissions cannot be granted or revoked.')
	).toBeTruthy();

	await press('Close');
	await waitFor(() => expect(screen.queryByText('SetControls')).toBeNull());

	await press(`Permissions for ${short(OTHER)}`);
	await screen.findByText('SetControls');
	expect(
		screen.getByText('This admin is deactivated. Permissions cannot be granted or revoked.')
	).toBeTruthy();
	expect(screen.queryByRole('button', { name: 'Grant a permission' })).toBeNull();
	expect(screen.queryByRole('button', { name: /^Revoke/ })).toBeNull();

	await tick('Only active');
	await waitFor(() => expect(screen.queryByText('SetControls')).toBeNull());
	expect(nav.current.search).toBe('');
});

test('in-flight NO_ACTIVE_ADMIN after switching admins does not lock the new admin', async () => {
	passkey();
	followGoto();
	nav.set(`/admins?admin=${DEACTIVATED}&activeOnly=false`);
	let markStarted!: () => void;
	const revokeStarted = new Promise<void>((resolve) => {
		markStarted = resolve;
	});
	let rejectRevoke!: (error: unknown) => void;
	const listAdmins = vi.fn(() => ({
		admins: [
			{ publicId: OTHER, email: 'b***@example.com' },
			{ publicId: DEACTIVATED, email: 'c***@example.com' }
		]
	}));
	await signedIn(['ListAdmins', 'ListPermissions', 'GrantPermission', 'RevokePermission'], {
		listAdmins,
		listPermissions: () => ({
			permissions: [{ method: methodPath('SetControls'), granter: { case: 'host', value: {} } }]
		}),
		revokePermission: () => {
			markStarted();
			return new Promise((_res, reject) => {
				rejectRevoke = reject;
			});
		}
	});
	render(Admins);
	await screen.findByText('SetControls');

	await press('Revoke SetControls');
	await submit(dialog());
	await revokeStarted;

	nav.set(`/admins?admin=${OTHER}&activeOnly=false`);
	await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
	await screen.findByText('SetControls');
	expect(listAdmins).toHaveBeenCalledTimes(1);

	rejectRevoke(refusal('NO_ACTIVE_ADMIN', 'not active', Code.NotFound));
	await waitFor(() => expect(listAdmins).toHaveBeenCalledTimes(2));
	expect(screen.queryByText(/This admin is deactivated/)).toBeNull();
	expect(screen.getByRole('button', { name: 'Grant a permission' })).toBeTruthy();
	expect(screen.getByRole('button', { name: 'Revoke SetControls' })).toBeTruthy();

	nav.set(`/admins?admin=${DEACTIVATED}&activeOnly=false`);
	expect(
		await screen.findByText('This admin is deactivated. Permissions cannot be granted or revoked.')
	).toBeTruthy();
	expect(screen.queryByRole('button', { name: 'Grant a permission' })).toBeNull();
});
