import { render, screen } from '@testing-library/svelte';
import type { Component } from 'svelte';
import { describe, expect, test, vi } from 'vitest';
import type { Method } from '#lib/api/client.ts';
import Dashboard from '../routes/+page.svelte';
import Account from '../routes/account/+page.svelte';
import Admins from '../routes/admins/+page.svelte';
import Controls from '../routes/controls/+page.svelte';
import Crons from '../routes/crons/+page.svelte';
import Keysets from '../routes/keysets/+page.svelte';
import Logs from '../routes/logs/+page.svelte';
import McpTokens from '../routes/mcp-tokens/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import Messages from '../routes/messages/+page.svelte';
import { pending, signedIn, unavailable } from './backend.ts';
import type { Backend } from './backend.ts';
import { press } from './page.ts';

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
