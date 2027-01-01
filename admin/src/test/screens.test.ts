import { readFileSync } from 'node:fs';
import { create, toBinary } from '@bufbuild/protobuf';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import type { Component } from 'svelte';
import { describe, expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import type { Method } from '#lib/api/client.ts';
import Loadable from '#lib/components/Loadable.svelte';
import PermissionsPanel from '#lib/components/PermissionsPanel.svelte';
import { Loaded } from '#lib/state/loaded.svelte.ts';
import {
	GrantPermissionRequestSchema,
	ReconcileStuckMeltRequestSchema
} from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import Dashboard from '../routes/+page.svelte';
import Account from '../routes/account/+page.svelte';
import Admins from '../routes/admins/+page.svelte';
import Controls from '../routes/controls/+page.svelte';
import Crons from '../routes/crons/+page.svelte';
import Keysets from '../routes/keysets/+page.svelte';
import Logs from '../routes/logs/+page.svelte';
import McpCalls from '../routes/mcp-calls/+page.svelte';
import McpTokens from '../routes/mcp-tokens/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import Messages from '../routes/messages/+page.svelte';
import { OTHER, at, passkey, pending, sent, signedIn, unavailable } from './backend.ts';
import type { Backend } from './backend.ts';
import { choose, dialog, press, submit, tick, type, visibleText } from './page.ts';

vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/admins') } }));

interface Case {
	readonly name: string;
	readonly screen: Component;
	readonly needs: Method | null;
	readonly call: keyof Backend;
	readonly what: string;
	readonly nothing: string | RegExp | null;
}

const CASES: readonly Case[] = [
	{
		name: 'solvency',
		screen: Dashboard,
		needs: 'GetSolvency',
		call: 'getSolvency',
		what: 'solvency',
		nothing: 'Solvency unknown'
	},
	{
		name: 'activity',
		screen: Dashboard,
		needs: 'GetActivity',
		call: 'getActivity',
		what: 'activity',
		nothing: 'Nobody minted or melted in this time.'
	},
	{
		name: 'melts',
		screen: Melts,
		needs: 'ListPendingMelts',
		call: 'listPendingMelts',
		what: 'pending melts',
		nothing: /No melt is pending/
	},
	{
		name: 'keysets',
		screen: Keysets,
		needs: 'ListKeysets',
		call: 'listKeysets',
		what: 'keysets',
		nothing: /no keyset yet/
	},
	{
		name: 'controls',
		screen: Controls,
		needs: 'GetControls',
		call: 'getControls',
		what: 'the controls',
		nothing: /Nobody has changed these controls yet/
	},
	{
		name: 'crons',
		screen: Crons,
		needs: 'ListCrons',
		call: 'listCrons',
		what: 'crons',
		nothing: /no crons/
	},
	{
		name: 'dead messages',
		screen: Messages,
		needs: 'ListDeadMessages',
		call: 'listDeadMessages',
		what: 'dead messages',
		nothing: /No dead messages/
	},
	{
		name: 'admin logs',
		screen: Logs,
		needs: 'ListAdminLogs',
		call: 'listAdminLogs',
		what: 'the admin logs',
		nothing: /No call matches/
	},
	{
		name: 'admins',
		screen: Admins,
		needs: 'ListAdmins',
		call: 'listAdmins',
		what: 'admins',
		nothing: 'No admin matches.'
	},
	{
		name: 'MCP tokens',
		screen: McpTokens,
		needs: 'ListMcpTokens',
		call: 'listMcpTokens',
		what: 'MCP tokens',
		nothing: 'Nobody has made an MCP token yet.'
	},
	{
		name: 'MCP calls',
		screen: McpCalls,
		needs: 'ListMcpCalls',
		call: 'listMcpCalls',
		what: 'MCP calls',
		nothing: /No MCP call matches/
	},
	{
		name: 'account',
		screen: Account,
		needs: null,
		call: 'listPasskeys',
		what: 'your passkeys',
		nothing: 'You have no passkey yet.'
	}
];

describe.each(CASES)('$name', ({ screen: Screen, needs, call, what, nothing }) => {
	const held = needs === null ? [] : [needs];

	test('shows that it is loading', async () => {
		await signedIn(held, { [call]: () => pending() });
		render(Screen);
		expect(screen.getByText(`Loading ${what}…`)).toBeTruthy();
	});

	test('says when there is nothing', async () => {
		await signedIn(held, { [call]: () => ({}) });
		render(Screen);
		expect(await screen.findByText(nothing ?? '')).toBeTruthy();
	});

	test('says what failed and recovers on a retry', async () => {
		let down = true;
		await signedIn(held, { [call]: () => (down ? unavailable() : {}) });
		render(Screen);
		const alert = await screen.findByRole('alert');
		expect(alert.textContent).toContain(`Could not load ${what}.`);
		expect(alert.textContent).toContain('LND is down');
		const retry = within(alert).getByRole('button', { name: `Try again to load ${what}` });
		expect(visibleText(retry)).toBe('Try again');
		expect(retry.textContent?.trim()).toBe(`Try again to load ${what}`);
		down = false;
		await press(`Try again to load ${what}`, alert);
		expect(await screen.findByText(nothing ?? '')).toBeTruthy();
		expect(alert.isConnected).toBe(false);
		expect(screen.queryByText(`Could not load ${what}.`, { exact: false })).toBeNull();
	});
});

test.each(CASES.filter(({ needs }) => needs !== null && needs !== 'GetActivity'))(
	'$name asks nothing of the API without its permission',
	async ({ screen: Screen, call }) => {
		const called = vi.fn(() => ({}));
		await signedIn([], { [call]: called });
		render(Screen);
		expect(screen.getByText(/You need the|can't see any figures/)).toBeTruthy();
		expect(called).not.toHaveBeenCalled();
	}
);

test('logs disable changes-only for read-only methods and restore prior state', async () => {
	const listAdminLogs = vi.fn(() => ({}));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));

	const checkbox = screen.getByLabelText('Only changes, not reads') as HTMLInputElement;
	expect(checkbox.checked).toBe(true);
	expect(checkbox.disabled).toBe(false);

	await choose('Method', 'GetSolvency');
	expect(checkbox.checked).toBe(false);
	expect(checkbox.disabled).toBe(true);
	expect(screen.getByText('Includes reads because this method is read-only.')).toBeTruthy();

	await press('Search');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(2));
	expect(sent(listAdminLogs, 1)).toMatchObject({
		methods: [methodPath('GetSolvency')],
		mutationsOnly: false
	});

	await choose('Method', 'RotateKeyset');
	expect(checkbox.disabled).toBe(false);
	expect(checkbox.checked).toBe(true);
	expect(screen.queryByText('Includes reads because this method is read-only.')).toBeNull();

	await tick('Only changes, not reads');
	expect(checkbox.checked).toBe(false);
	await choose('Method', 'ListKeysets');
	expect(checkbox.disabled).toBe(true);
	await choose('Method', '');
	expect(checkbox.disabled).toBe(false);
	expect(checkbox.checked).toBe(false);
});

test('logs block inverted UTC date ranges and show an inline alert', async () => {
	const listAdminLogs = vi.fn(() => ({}));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));

	expect(screen.getByText(/Times are in UTC/)).toBeTruthy();

	const fromInput = screen.getByLabelText('From (UTC)') as HTMLInputElement;
	const toInput = screen.getByLabelText('To (UTC)') as HTMLInputElement;
	await type('From (UTC)', '2026-12-24T12:00');
	await type('To (UTC)', '2026-12-24T10:00');
	expect(fromInput.max).toBe('2026-12-24T10:00');
	expect(toInput.min).toBe('2026-12-24T12:00');

	await press('Search');
	expect(listAdminLogs).toHaveBeenCalledTimes(1);
	const alert = screen.getByRole('alert');
	expect(alert.textContent).toContain('From (UTC) must be at or before To (UTC).');

	await type('To (UTC)', '2026-12-24T13:00');
	expect(screen.queryByRole('alert')).toBeNull();
	await press('Search');
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(2));
});

test('logs show the range alert when the browser refuses to submit the form', async () => {
	await signedIn(['ListAdminLogs'], { listAdminLogs: () => ({}) });
	render(Logs);
	const refuse = async () => {
		const invalid = new Event('invalid', { cancelable: true });
		await fireEvent(screen.getByLabelText('From (UTC)'), invalid);
		return invalid.defaultPrevented;
	};

	expect(await refuse()).toBe(false);
	expect(screen.queryByRole('alert')).toBeNull();

	await type('From (UTC)', '2026-12-24T12:00');
	await type('To (UTC)', '2026-12-24T10:00');
	expect(await refuse()).toBe(true);
	expect(screen.getByRole('alert').textContent).toContain('From (UTC) must be at or before');
});

test('logs render formatted labels, oneof empties, and redacted nested fields', async () => {
	const grantBody = toBinary(
		GrantPermissionRequestSchema,
		create(GrantPermissionRequestSchema, {
			publicId: '0194b701',
			method: methodPath('GetSolvency'),
			expiry: { case: 'never', value: {} }
		})
	);
	const settleBody = toBinary(
		ReconcileStuckMeltRequestSchema,
		create(ReconcileStuckMeltRequestSchema, {
			id: 48n,
			resolution: {
				case: 'settle',
				value: { preimage: 'secret-preimage', feePaidSatoshis: 42n }
			}
		})
	);
	await signedIn(['ListAdminLogs'], {
		listAdminLogs: () => ({
			logs: [
				{
					id: 2n,
					at: at('2026-12-24T03:42:18Z'),
					method: methodPath('GrantPermission'),
					requestBody: grantBody,
					responseCode: 0
				},
				{
					id: 1n,
					at: at('2026-12-24T03:38:04Z'),
					method: methodPath('ReconcileStuckMelt'),
					requestBody: settleBody,
					responseCode: 0
				}
			]
		})
	});
	const { container } = render(Logs);
	expect((await screen.findByText('Public ID:')).parentElement?.textContent).toBe(
		'Public ID: 0194b701'
	);
	expect(screen.getByText('Expiry:').parentElement?.textContent).toBe('Expiry: Never');
	expect(screen.getByText('Settle · Preimage:').parentElement?.textContent).toBe(
		'Settle · Preimage: [redacted]'
	);
	expect(screen.getByText('Settle · Fee paid satoshis:').parentElement?.textContent).toBe(
		'Settle · Fee paid satoshis: 42'
	);
	expect(container.textContent).not.toContain('secret-preimage');
});

test('dashboard exposes distinct retry names when solvency and activity both fail', async () => {
	await signedIn(['GetSolvency', 'GetActivity'], {
		getSolvency: () => unavailable(),
		getActivity: () => unavailable()
	});

	render(Dashboard);
	const solvencyRetry = await screen.findByRole('button', {
		name: 'Try again to load solvency'
	});
	const activityRetry = await screen.findByRole('button', {
		name: 'Try again to load activity'
	});

	expect(visibleText(solvencyRetry)).toBe('Try again');
	expect(visibleText(activityRetry)).toBe('Try again');
	expect(solvencyRetry.textContent?.trim()).toBe('Try again to load solvency');
	expect(activityRetry.textContent?.trim()).toBe('Try again to load activity');
	expect(new Set([solvencyRetry.textContent?.trim(), activityRetry.textContent?.trim()]).size).toBe(
		2
	);
});

test('permissions panel exposes distinct retry names when nested loadables fail', async () => {
	passkey();
	let liveLoads = 0;
	let pastLoads = 0;
	await signedIn(['ListPermissions', 'GrantPermission'], {
		listPermissions: (request) => {
			if (request.status?.kind.case === 'past') {
				pastLoads += 1;
				return unavailable();
			}
			liveLoads += 1;
			return liveLoads === 1 ? { permissions: [] } : unavailable();
		},
		grantPermission: () => ({})
	});

	render(PermissionsPanel, { publicId: OTHER });
	await screen.findByText('This admin has no permissions now.');

	await fireEvent.click(screen.getByText('Past permissions'));
	const pastRetry = await screen.findByRole('button', {
		name: 'Try again to load past permissions'
	});
	expect(visibleText(pastRetry)).toBe('Try again');

	await press('Grant a permission');
	const modal = dialog();
	await choose('Permission', 'GetSolvency', modal);
	await submit(modal);

	await waitFor(() => {
		expect(pastLoads).toBe(2);
		expect(screen.getAllByRole('button', { name: /^Try again/ })).toHaveLength(2);
	});
	const liveRetry = screen.getByRole('button', { name: 'Try again to load permissions' });
	const currentPastRetry = screen.getByRole('button', {
		name: 'Try again to load past permissions'
	});
	const retryButtons = screen.getAllByRole('button', { name: /^Try again/ });
	expect(retryButtons).toEqual([liveRetry, currentPastRetry]);
	for (const button of retryButtons) {
		expect(visibleText(button)).toBe('Try again');
	}
	const retryNames = retryButtons.map((button) => button.textContent?.trim() ?? '');
	expect(retryNames).toEqual([
		'Try again to load permissions',
		'Try again to load past permissions'
	]);
	expect(new Set(retryNames).size).toBe(2);
});

test('dead messages expose unique summary names with unchanged visible text', async () => {
	await signedIn(['ListDeadMessages'], {
		listDeadMessages: () => ({
			messages: [
				{
					id: 9n,
					address: 'melt.pay',
					lastError: 'no route',
					attempts: 4,
					revivals: 0,
					payload: '{"melt":9}'
				},
				{
					id: 10n,
					address: 'melt.pay',
					lastError: 'timeout',
					attempts: 6,
					revivals: 1,
					payload: '{"melt":10}'
				}
			]
		})
	});

	const { container } = render(Messages);
	await screen.findByText('no route');

	const summaries = [...container.querySelectorAll('summary')];
	expect(summaries).toHaveLength(2);
	const names = summaries.map((summary) => summary.textContent?.trim() ?? '');
	for (const summary of summaries) {
		expect(visibleText(summary)).toBe('Contents');
	}
	expect(names).toEqual(['Contents for message 9', 'Contents for message 10']);
	expect(new Set(names).size).toBe(2);
});

test('Loadable rejects blank subjects and trims surrounding whitespace', async () => {
	const children = createRawSnippet(() => ({ render: () => '<p>Ready</p>' }));
	const ready = new Loaded<string>(() => Promise.resolve('ok'));
	await ready.refresh();
	expect(() => render(Loadable, { of: ready, what: '', children })).toThrow(
		'Loadable requires a non-empty what.'
	);
	expect(() => render(Loadable, { of: ready, what: '   ', children })).toThrow(
		'Loadable requires a non-empty what.'
	);

	const failing = new Loaded<string>(() => Promise.reject(new Error('boom')));
	void failing.refresh();
	render(Loadable, { of: failing, what: '  solvency  ', children });
	const retry = await screen.findByRole('button', { name: 'Try again to load solvency' });
	expect(visibleText(retry)).toBe('Try again');
	expect(retry.textContent?.trim()).toBe('Try again to load solvency');
});

test('controls holding .hush context spans establish a relative containing block', () => {
	const cases = [
		{ path: '../lib/components/Loadable.svelte', selector: 'button' },
		{ path: '../routes/mcp-calls/+page.svelte', selector: 'summary' },
		{ path: '../routes/messages/+page.svelte', selector: 'summary' }
	] as const;

	for (const { path, selector } of cases) {
		const source = readFileSync(new URL(path, import.meta.url), 'utf8');
		const style = source.match(/<style[^>]*>([\s\S]*?)<\/style>/)?.[1] ?? '';
		const rule = style.match(new RegExp(`(?:^|\\n)\\s*${selector}\\s*\\{([^}]*)\\}`))?.[1] ?? '';
		expect(rule, `${path} ${selector} rule`).toMatch(/position:\s*relative;/);
	}
});
