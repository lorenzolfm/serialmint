import { timestampFromMs } from '@bufbuild/protobuf/wkt';
import { render, screen, waitFor } from '@testing-library/svelte';
import type { Component } from 'svelte';
import { describe, expect, test, vi } from 'vitest';
import type { Method } from '#lib/api/client.ts';
import { dateTime } from '#lib/format.ts';
import Dashboard from '../routes/+page.svelte';
import Admins from '../routes/admins/+page.svelte';
import Controls from '../routes/controls/+page.svelte';
import Crons from '../routes/crons/+page.svelte';
import Keysets from '../routes/keysets/+page.svelte';
import Logs from '../routes/logs/+page.svelte';
import McpCalls from '../routes/mcp-calls/+page.svelte';
import McpTokens from '../routes/mcp-tokens/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import Messages from '../routes/messages/+page.svelte';
import { passkey, sent, signedIn } from './backend.ts';
import type { Backend } from './backend.ts';
import { dialog, press, submit, tick, type } from './page.ts';

vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/admins') } }));

interface RouteCase {
	readonly name: string;
	readonly screen: Component;
	readonly needs: Method;
	readonly call: keyof Backend;
}

const ROUTES: readonly RouteCase[] = [
	{ name: 'dashboard', screen: Dashboard, needs: 'GetSolvency', call: 'getSolvency' },
	{ name: 'controls', screen: Controls, needs: 'GetControls', call: 'getControls' },
	{ name: 'keysets', screen: Keysets, needs: 'ListKeysets', call: 'listKeysets' },
	{ name: 'melts', screen: Melts, needs: 'ListPendingMelts', call: 'listPendingMelts' },
	{ name: 'crons', screen: Crons, needs: 'ListCrons', call: 'listCrons' },
	{ name: 'dead messages', screen: Messages, needs: 'ListDeadMessages', call: 'listDeadMessages' },
	{ name: 'admins', screen: Admins, needs: 'ListAdmins', call: 'listAdmins' },
	{ name: 'admin logs', screen: Logs, needs: 'ListAdminLogs', call: 'listAdminLogs' },
	{ name: 'MCP tokens', screen: McpTokens, needs: 'ListMcpTokens', call: 'listMcpTokens' },
	{ name: 'MCP calls', screen: McpCalls, needs: 'ListMcpCalls', call: 'listMcpCalls' }
];

const FIRST_MILLISECONDS = Date.UTC(2026, 11, 26, 10, 0, 0);
const SECOND_MILLISECONDS = Date.UTC(2026, 11, 26, 10, 5, 0);

describe.each(ROUTES)('$name header controls', ({ screen: Screen, needs, call }) => {
	test('hides refresh without permission and fires no RPC', async () => {
		const rpc = vi.fn(() => ({}));
		await signedIn([], { [call]: rpc });
		render(Screen);
		expect(screen.queryByRole('button', { name: /Refresh/ })).toBeNull();
		expect(rpc).not.toHaveBeenCalled();
	});

	test('disables refresh while loading and updates the timestamp', async () => {
		const now = vi.spyOn(Date, 'now').mockReturnValue(FIRST_MILLISECONDS);
		const first = Promise.withResolvers<Record<string, never>>();
		const second = Promise.withResolvers<Record<string, never>>();
		const rpc = vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);

		await signedIn([needs], { [call]: rpc });
		render(Screen);

		const initial = screen.getByRole<HTMLButtonElement>('button', { name: 'Refreshing…' });
		expect(initial.disabled).toBe(false);
		expect(initial.getAttribute('aria-disabled')).toBe('true');
		expect(initial.getAttribute('aria-busy')).toBe('true');
		expect(screen.queryByText(/^Updated /)).toBeNull();

		first.resolve({});
		const ready = await screen.findByRole<HTMLButtonElement>('button', { name: 'Refresh' });
		expect(ready.disabled).toBe(false);
		expect(ready.getAttribute('aria-disabled')).toBeNull();
		expect(ready.getAttribute('aria-busy')).toBe('false');
		const updated = screen.getByText(`Updated ${dateTime(timestampFromMs(FIRST_MILLISECONDS))}`);
		expect(updated.classList.contains('soft')).toBe(true);
		expect(updated.classList.contains('small')).toBe(true);
		expect(updated.classList.contains('when')).toBe(true);

		now.mockReturnValue(SECOND_MILLISECONDS);
		await press('Refresh');
		await waitFor(() => expect(rpc).toHaveBeenCalledTimes(2));
		const reloading = screen.getByRole<HTMLButtonElement>('button', { name: 'Refreshing…' });
		expect(reloading.disabled).toBe(false);
		expect(reloading.getAttribute('aria-disabled')).toBe('true');
		expect(reloading.getAttribute('aria-busy')).toBe('true');

		second.resolve({});
		await waitFor(() => {
			const done = screen.getByRole<HTMLButtonElement>('button', { name: 'Refresh' });
			expect(done.disabled).toBe(false);
			expect(done.getAttribute('aria-disabled')).toBeNull();
		});
		expect(
			screen.getByText(`Updated ${dateTime(timestampFromMs(SECOND_MILLISECONDS))}`)
		).toBeTruthy();
	});
});

test('dashboard gates refresh on either GetSolvency or GetActivity', async () => {
	const getSolvency = vi.fn(() => ({}));
	const getActivity = vi.fn(() => ({}));
	await signedIn([], { getSolvency, getActivity });
	const none = render(Dashboard);
	expect(screen.queryByRole('button', { name: /Refresh/ })).toBeNull();
	expect(getSolvency).not.toHaveBeenCalled();
	expect(getActivity).not.toHaveBeenCalled();
	none.unmount();

	await signedIn(['GetActivity'], { getSolvency, getActivity });
	render(Dashboard);
	expect(await screen.findByRole('button', { name: 'Refresh' })).toBeTruthy();
	expect(getSolvency).not.toHaveBeenCalled();
	expect(getActivity).toHaveBeenCalledOnce();
});

test('admins hides Only active without ListAdmins', async () => {
	const listAdmins = vi.fn(() => ({}));
	await signedIn([], { listAdmins });
	render(Admins);
	expect(screen.queryByLabelText('Only active')).toBeNull();
	expect(screen.queryByRole('button', { name: /Refresh/ })).toBeNull();
	expect(listAdmins).not.toHaveBeenCalled();
});

test('admins Only active toggle refreshes and updates loading state and timestamp', async () => {
	const now = vi.spyOn(Date, 'now').mockReturnValue(FIRST_MILLISECONDS);
	const second = Promise.withResolvers<Record<string, never>>();
	const listAdmins = vi.fn().mockReturnValueOnce({}).mockReturnValueOnce(second.promise);

	await signedIn(['ListAdmins'], { listAdmins });
	render(Admins);

	await screen.findByRole('button', { name: 'Refresh' });
	expect(screen.getByText(`Updated ${dateTime(timestampFromMs(FIRST_MILLISECONDS))}`)).toBeTruthy();

	now.mockReturnValue(SECOND_MILLISECONDS);
	await tick('Only active');
	await waitFor(() => expect(listAdmins).toHaveBeenCalledTimes(2));
	expect(sent(listAdmins, 1)).toMatchObject({ activeOnly: false });

	const reloading = screen.getByRole<HTMLButtonElement>('button', { name: 'Refreshing…' });
	expect(reloading.disabled).toBe(false);
	expect(reloading.getAttribute('aria-disabled')).toBe('true');

	second.resolve({});
	await waitFor(() => {
		const done = screen.getByRole<HTMLButtonElement>('button', { name: 'Refresh' });
		expect(done.disabled).toBe(false);
		expect(done.getAttribute('aria-disabled')).toBeNull();
	});
	expect(
		screen.getByText(`Updated ${dateTime(timestampFromMs(SECOND_MILLISECONDS))}`)
	).toBeTruthy();
});

test('MCP tokens allows creating a token without ListMcpTokens and never calls it', async () => {
	passkey();
	const listMcpTokens = vi.fn(() => ({}));
	const createMcpToken = vi.fn(() => ({
		publicId: 'id-of-agent',
		token: 'serialmint_mcp_only-create'
	}));
	await signedIn(['CreateMcpToken'], { listMcpTokens, createMcpToken });
	render(McpTokens);
	expect(screen.getByRole('button', { name: 'Create a token' })).toBeTruthy();
	expect(screen.queryByRole('button', { name: /Refresh/ })).toBeNull();
	expect(listMcpTokens).not.toHaveBeenCalled();

	await press('Create a token');
	await type('Name', 'agent', dialog());
	await submit();
	expect(await screen.findByText('serialmint_mcp_only-create')).toBeTruthy();
	expect(createMcpToken).toHaveBeenCalledOnce();
	expect(listMcpTokens).not.toHaveBeenCalled();
});
