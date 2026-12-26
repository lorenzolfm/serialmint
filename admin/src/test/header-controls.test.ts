import { timestampFromMs } from '@bufbuild/protobuf/wkt';
import { render, screen, waitFor } from '@testing-library/svelte';
import type { Component } from 'svelte';
import { afterEach, describe, expect, test, vi } from 'vitest';
import type { Method } from '#lib/api/client.ts';
import { dateTime } from '#lib/format.ts';
import Dashboard from '../routes/+page.svelte';
import Admins from '../routes/admins/+page.svelte';
import Crons from '../routes/crons/+page.svelte';
import McpTokens from '../routes/mcp-tokens/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import { sent, signedIn } from './backend.ts';
import type { Backend } from './backend.ts';
import { press, tick } from './page.ts';

vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/admins') } }));

interface Deferred<T> {
	readonly promise: Promise<T>;
	readonly resolve: (value: T) => void;
}

function deferred<T>(): Deferred<T> {
	let resolve!: (value: T) => void;
	const promise = new Promise<T>((done) => {
		resolve = done;
	});
	return { promise, resolve };
}

interface RouteCase {
	readonly name: string;
	readonly screen: Component;
	readonly needs: Method;
	readonly call: keyof Backend;
}

const ROUTES: readonly RouteCase[] = [
	{ name: 'dashboard', screen: Dashboard, needs: 'GetSolvency', call: 'getSolvency' },
	{ name: 'melts', screen: Melts, needs: 'ListPendingMelts', call: 'listPendingMelts' },
	{ name: 'crons', screen: Crons, needs: 'ListCrons', call: 'listCrons' },
	{ name: 'admins', screen: Admins, needs: 'ListAdmins', call: 'listAdmins' },
	{ name: 'MCP tokens', screen: McpTokens, needs: 'ListMcpTokens', call: 'listMcpTokens' }
];

const FIRST_MS = Date.UTC(2026, 11, 26, 10, 0, 0);
const SECOND_MS = Date.UTC(2026, 11, 26, 10, 5, 0);

afterEach(() => {
	vi.restoreAllMocks();
});

describe.each(ROUTES)('$name header controls', ({ screen: Screen, needs, call }) => {
	test('hides refresh without permission and fires no RPC', async () => {
		const rpc = vi.fn(() => ({}));
		await signedIn([], { [call]: rpc });
		render(Screen);
		expect(screen.queryByRole('button', { name: /Refresh/ })).toBeNull();
		expect(rpc).not.toHaveBeenCalled();
	});

	test('disables refresh while loading and updates the timestamp', async () => {
		const now = vi.spyOn(Date, 'now').mockReturnValue(FIRST_MS);
		const first = deferred<Record<string, never>>();
		const second = deferred<Record<string, never>>();
		const rpc = vi.fn().mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);

		await signedIn([needs], { [call]: rpc });
		render(Screen);

		const initial = screen.getByRole('button', { name: 'Refreshing…' }) as HTMLButtonElement;
		expect(initial.disabled).toBe(true);
		expect(screen.queryByText(/^Updated /)).toBeNull();

		first.resolve({});
		const ready = (await screen.findByRole('button', { name: 'Refresh' })) as HTMLButtonElement;
		expect(ready.disabled).toBe(false);
		const updated = screen.getByText(`Updated ${dateTime(timestampFromMs(FIRST_MS))}`);
		expect(updated.classList.contains('soft')).toBe(true);
		expect(updated.classList.contains('small')).toBe(true);
		expect(updated.classList.contains('when')).toBe(true);

		now.mockReturnValue(SECOND_MS);
		await press('Refresh');
		await waitFor(() => expect(rpc).toHaveBeenCalledTimes(2));
		const reloading = screen.getByRole('button', { name: 'Refreshing…' }) as HTMLButtonElement;
		expect(reloading.disabled).toBe(true);

		second.resolve({});
		await waitFor(() => {
			const done = screen.getByRole('button', { name: 'Refresh' }) as HTMLButtonElement;
			expect(done.disabled).toBe(false);
		});
		expect(screen.getByText(`Updated ${dateTime(timestampFromMs(SECOND_MS))}`)).toBeTruthy();
	});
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
	const now = vi.spyOn(Date, 'now').mockReturnValue(FIRST_MS);
	const second = deferred<Record<string, never>>();
	const listAdmins = vi.fn().mockReturnValueOnce({}).mockReturnValueOnce(second.promise);

	await signedIn(['ListAdmins'], { listAdmins });
	render(Admins);

	await screen.findByRole('button', { name: 'Refresh' });
	expect(screen.getByText(`Updated ${dateTime(timestampFromMs(FIRST_MS))}`)).toBeTruthy();

	now.mockReturnValue(SECOND_MS);
	await tick('Only active');
	await waitFor(() => expect(listAdmins).toHaveBeenCalledTimes(2));
	expect(sent(listAdmins, 1)).toMatchObject({ activeOnly: false });

	const reloading = screen.getByRole('button', { name: 'Refreshing…' }) as HTMLButtonElement;
	expect(reloading.disabled).toBe(true);

	second.resolve({});
	await waitFor(() => {
		const done = screen.getByRole('button', { name: 'Refresh' }) as HTMLButtonElement;
		expect(done.disabled).toBe(false);
	});
	expect(screen.getByText(`Updated ${dateTime(timestampFromMs(SECOND_MS))}`)).toBeTruthy();
});

test('MCP tokens shows Create a token without Refresh when lacking ListMcpTokens', async () => {
	const listMcpTokens = vi.fn(() => ({}));
	await signedIn(['CreateMcpToken'], { listMcpTokens });
	render(McpTokens);
	expect(screen.getByRole('button', { name: 'Create a token' })).toBeTruthy();
	expect(screen.queryByRole('button', { name: /Refresh/ })).toBeNull();
	expect(listMcpTokens).not.toHaveBeenCalled();
});
