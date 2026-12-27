import { create, toBinary } from '@bufbuild/protobuf';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import type { Component } from 'svelte';
import { describe, expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import type { Method } from '#lib/api/client.ts';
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
import { at, pending, sent, signedIn, unavailable } from './backend.ts';
import type { Backend } from './backend.ts';
import { choose, press, tick, type } from './page.ts';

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
		down = false;
		await press('Try again', alert);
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
