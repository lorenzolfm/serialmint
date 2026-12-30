import { timestampFromMs } from '@bufbuild/protobuf/wkt';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { createRawSnippet, flushSync } from 'svelte';
import type { Component, Snippet } from 'svelte';
import { expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import Frame from '#lib/components/Frame.svelte';
import Identifier from '#lib/components/Identifier.svelte';
import Loadable from '#lib/components/Loadable.svelte';
import MoreRows from '#lib/components/MoreRows.svelte';
import RefreshButton from '#lib/components/RefreshButton.svelte';
import { dateTime } from '#lib/format.ts';
import { OutboxState } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { Loaded, Paged } from '#lib/state/loaded.svelte.ts';
import type { Page } from '#lib/state/loaded.svelte.ts';
import { notice } from '#lib/state/notice.svelte.ts';
import Admins from '../routes/admins/+page.svelte';
import Logs from '../routes/logs/+page.svelte';
import McpCalls from '../routes/mcp-calls/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import { ME, OTHER, at, signedIn, unavailable } from './backend.ts';
import { choose, press, submit, type } from './page.ts';

const children = createRawSnippet(() => ({ render: () => '<p>Inside</p>' }));

function stubClipboard(writeText: (value: string) => Promise<void>) {
	const spy = vi.fn(writeText);
	vi.stubGlobal('navigator', { clipboard: { writeText: spy } });
	return spy;
}

test('Frame mounts persistent status and alert live regions when no notice is active', async () => {
	await signedIn([]);
	render(Frame, { children });

	const status = screen.getByRole('status');
	const alert = screen.getByRole('alert');

	expect(status.classList.contains('hush')).toBe(true);
	expect(status.getAttribute('aria-atomic')).toBe('true');
	expect(status.textContent).toBe('');

	expect(alert.classList.contains('hush')).toBe(true);
	expect(alert.getAttribute('aria-atomic')).toBe('true');
	expect(alert.textContent).toBe('');

	const main = screen.getByRole('main');
	expect(main.querySelector('.told')).toBeNull();
	expect(main.querySelector('.banner')).toBeNull();
});

test('notice.show and notice.fail update live regions without Dismiss text', async () => {
	await signedIn([]);
	render(Frame, { children });

	const status = screen.getByRole('status');
	const alert = screen.getByRole('alert');
	const main = screen.getByRole('main');

	flushSync(() => notice.show('Keyset 00new is active now.'));
	expect(status.textContent).toBe('Keyset 00new is active now.');
	expect(status.textContent).not.toContain('Dismiss');
	expect(alert.textContent).toBe('');
	expect(within(main).getByText('Keyset 00new is active now.')).toBeTruthy();

	flushSync(() => notice.fail('You are still signed in.'));
	expect(alert.textContent).toBe('You are still signed in.');
	expect(alert.textContent).not.toContain('Dismiss');
	expect(status.textContent).toBe('');
	expect(within(main).getByText('You are still signed in.')).toBeTruthy();

	await press('Dismiss', main);
	expect(main.querySelector('.banner')).toBeNull();
	expect(screen.getByRole('status')).toBe(status);
	expect(screen.getByRole('alert')).toBe(alert);
	expect(status.textContent).toBe('');
	expect(alert.textContent).toBe('');
});

test('a repeated announcement replaces its element, so screen readers hear it again', async () => {
	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');

	flushSync(() => notice.announce({ tone: 'good', text: 'Copied keyset ID' }));
	const first = status.firstElementChild;
	expect(first?.textContent).toBe('Copied keyset ID');

	flushSync(() => notice.announce({ tone: 'good', text: 'Copied keyset ID' }));
	expect(status.textContent).toBe('Copied keyset ID');
	expect(status.firstElementChild).not.toBe(first);
	expect(first?.isConnected).toBe(false);
});

test('a spoken message leaves its live region after 7 seconds and its banner stays', async () => {
	vi.useFakeTimers();
	try {
		await signedIn([]);
		render(Frame, { children });
		const status = screen.getByRole('status');
		const alert = screen.getByRole('alert');

		flushSync(() => notice.show('Melt 7 is settled.'));
		vi.advanceTimersByTime(6_999);
		flushSync();
		expect(status.textContent).toBe('Melt 7 is settled.');

		flushSync(() => notice.fail('You are still signed in.'));
		vi.advanceTimersByTime(6_999);
		flushSync();
		expect(status.textContent).toBe('');
		expect(alert.textContent).toBe('You are still signed in.');

		vi.advanceTimersByTime(1);
		flushSync();
		expect(alert.textContent).toBe('');
		expect(within(screen.getByRole('main')).getByText('You are still signed in.')).toBeTruthy();
	} finally {
		vi.useRealTimers();
	}
});

test('Identifier aligns Label in Name and announces copy feedback via Frame', async () => {
	const writeText = stubClipboard(() => Promise.resolve());
	await signedIn([]);
	render(Frame, { children });
	render(Identifier, { value: '009a1f293253e41e', label: 'keyset ID' });

	const status = screen.getByRole('status');
	const button = screen.getByRole('button', { name: 'Copy keyset ID' });
	expect(button.textContent?.trim()).toBe('Copy keyset ID');

	button.focus();
	await fireEvent.click(button);

	await waitFor(() =>
		expect(screen.getByRole('button', { name: 'Copied keyset ID' })).toBe(button)
	);
	expect(writeText).toHaveBeenCalledWith('009a1f293253e41e');
	expect(status.textContent).toBe('Copied keyset ID');
	expect(document.activeElement).toBe(button);
	expect(screen.getByRole('main').querySelector('.banner')).toBeNull();

	await fireEvent.blur(button);
	expect(screen.getByRole('button', { name: 'Copy keyset ID' })).toBe(button);
});

test('Identifier shows and announces a refused copy until the button loses focus', async () => {
	let refused = true;
	stubClipboard(() => (refused ? Promise.reject(new Error('denied')) : Promise.resolve()));
	await signedIn([]);
	render(Frame, { children });
	render(Identifier, { value: '009a1f293253e41e', label: 'keyset ID' });

	const status = screen.getByRole('status');
	const alert = screen.getByRole('alert');
	const button = screen.getByRole('button', { name: 'Copy keyset ID' });

	await fireEvent.click(button);
	await waitFor(() => expect(alert.textContent).toBe('Could not copy keyset ID'));
	expect(screen.getByRole('button', { name: 'Could not copy keyset ID' })).toBe(button);
	expect(status.textContent).toBe('');

	await fireEvent.blur(button);
	expect(screen.getByRole('button', { name: 'Copy keyset ID' })).toBe(button);

	refused = false;
	await fireEvent.click(button);
	await waitFor(() => expect(status.textContent).toBe('Copied keyset ID'));
	expect(alert.textContent).toBe('');
	expect(screen.getByRole('button', { name: 'Copied keyset ID' })).toBe(button);
});

test('multiple Identifiers share one persistent status and alert live region', async () => {
	await signedIn([]);
	render(Frame, { children });
	render(Identifier, { value: '009a1f293253e41e', label: 'first keyset ID' });
	render(Identifier, { value: '00b1c2d3e4f5a6b7', label: 'second keyset ID' });

	expect(screen.getAllByRole('status')).toHaveLength(1);
	expect(screen.getAllByRole('alert')).toHaveLength(1);
});

test('RefreshButton keeps focus, guards clicks, and announces settled updates', async () => {
	const firstMs = Date.UTC(2026, 11, 26, 10, 0, 0);
	const secondMs = Date.UTC(2026, 11, 26, 10, 5, 0);
	const onrefresh = vi.fn();

	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');

	const view = render(RefreshButton, {
		loading: true,
		loadedAtMilliseconds: null,
		onrefresh
	});

	const button = screen.getByRole<HTMLButtonElement>('button', { name: 'Refreshing…' });
	expect(button.disabled).toBe(false);
	expect(button.getAttribute('aria-disabled')).toBe('true');
	expect(button.getAttribute('aria-busy')).toBe('true');
	button.focus();
	await fireEvent.click(button);
	expect(onrefresh).not.toHaveBeenCalled();

	await view.rerender({ loading: false, loadedAtMilliseconds: firstMs, onrefresh });
	expect(status.textContent).toBe('');
	expect(document.activeElement).toBe(button);

	await fireEvent.click(button);
	expect(onrefresh).toHaveBeenCalledTimes(1);

	await view.rerender({ loading: true, loadedAtMilliseconds: firstMs, onrefresh });
	expect(button.getAttribute('aria-disabled')).toBe('true');
	expect(button.getAttribute('aria-busy')).toBe('true');
	expect(document.activeElement).toBe(button);
	await fireEvent.click(button);
	expect(onrefresh).toHaveBeenCalledTimes(1);

	await view.rerender({ loading: false, loadedAtMilliseconds: secondMs, onrefresh });
	expect(button.getAttribute('aria-disabled')).toBeNull();
	expect(button.getAttribute('aria-busy')).toBe('false');
	expect(document.activeElement).toBe(button);
	expect(status.textContent).toBe(`Updated ${dateTime(timestampFromMs(secondMs))}.`);

	flushSync(() => notice.hush());
	await fireEvent.click(button);
	await view.rerender({ loading: true, loadedAtMilliseconds: secondMs, onrefresh });
	await view.rerender({ loading: false, loadedAtMilliseconds: secondMs, onrefresh });
	expect(status.textContent).toBe('');
});

test('Admins refresh announces once without duplicating initial or failed loads', async () => {
	const firstMs = Date.UTC(2026, 11, 26, 10, 0, 0);
	const secondMs = Date.UTC(2026, 11, 26, 10, 5, 0);
	const now = vi.spyOn(Date, 'now').mockReturnValue(firstMs);
	const announce = vi.spyOn(notice, 'announce');
	const second = Promise.withResolvers<{ admins: [] }>();
	const listAdmins = vi
		.fn()
		.mockResolvedValueOnce({ admins: [] })
		.mockReturnValueOnce(second.promise)
		.mockImplementationOnce(() => unavailable());

	await signedIn(['ListAdmins'], { listAdmins });
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(Admins);

	const button = await screen.findByRole<HTMLButtonElement>('button', { name: 'Refresh' });
	expect(status.textContent).toBe('');
	expect(announce).not.toHaveBeenCalled();

	button.focus();
	now.mockReturnValue(secondMs);
	await fireEvent.click(button);
	expect(document.activeElement).toBe(button);
	expect(button.getAttribute('aria-disabled')).toBe('true');

	await fireEvent.click(button);
	expect(listAdmins).toHaveBeenCalledTimes(2);

	second.resolve({ admins: [] });
	await waitFor(() => expect(button.getAttribute('aria-disabled')).toBeNull());
	expect(document.activeElement).toBe(button);
	expect(status.textContent).toBe('No admin matches.');
	expect(announce).toHaveBeenCalledTimes(1);

	flushSync(() => notice.hush());
	await fireEvent.click(button);
	await screen.findByText(/Could not load admins\./);
	expect(status.textContent).toBe('');
	expect(announce).toHaveBeenCalledTimes(1);
});

test('RefreshButton announces recovery after an initial load fails', async () => {
	const recoveredMs = Date.UTC(2026, 11, 26, 10, 10, 0);
	const now = vi.spyOn(Date, 'now').mockReturnValue(recoveredMs);
	const listPendingMelts = vi
		.fn()
		.mockImplementationOnce(() => unavailable())
		.mockResolvedValueOnce({ melts: [] });

	await signedIn(['ListPendingMelts'], { listPendingMelts });
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(Melts);

	await screen.findByText(/Could not load pending melts\./);
	expect(status.textContent).toBe('');

	const button = screen.getByRole<HTMLButtonElement>('button', { name: 'Refresh' });
	now.mockReturnValue(recoveredMs);
	await fireEvent.click(button);
	await waitFor(() =>
		expect(status.textContent).toBe(`Updated ${dateTime(timestampFromMs(recoveredMs))}.`)
	);
});

test('RefreshButton clears pending click state after a fast failure', async () => {
	const firstMs = Date.UTC(2026, 11, 26, 10, 0, 0);
	const laterMs = Date.UTC(2026, 11, 26, 10, 15, 0);
	const onrefresh = vi.fn(() => Promise.resolve());

	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');
	const view = render(RefreshButton, {
		loading: false,
		loadedAtMilliseconds: firstMs,
		onrefresh
	});

	await fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
	expect(onrefresh).toHaveBeenCalledTimes(1);
	await Promise.resolve();

	await view.rerender({ loading: false, loadedAtMilliseconds: laterMs, onrefresh });
	expect(status.textContent).toBe('');
});

test('RefreshButton does not announce when announce is false', async () => {
	const firstMs = Date.UTC(2026, 11, 26, 10, 0, 0);
	const secondMs = Date.UTC(2026, 11, 26, 10, 5, 0);
	const onrefresh = vi.fn();
	const announce = vi.spyOn(notice, 'announce');

	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');
	const view = render(RefreshButton, {
		loading: false,
		loadedAtMilliseconds: firstMs,
		onrefresh,
		announce: false
	});

	await fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
	expect(onrefresh).toHaveBeenCalledTimes(1);

	await view.rerender({
		loading: true,
		loadedAtMilliseconds: firstMs,
		onrefresh,
		announce: false
	});
	await view.rerender({
		loading: false,
		loadedAtMilliseconds: secondMs,
		onrefresh,
		announce: false
	});
	expect(announce).not.toHaveBeenCalled();
	expect(status.textContent).toBe('');
});

test('RefreshButton clears rejected async onrefresh cleanly', async () => {
	const firstMs = Date.UTC(2026, 11, 26, 10, 0, 0);
	const secondMs = Date.UTC(2026, 11, 26, 10, 5, 0);
	const onrefresh = vi.fn(() => Promise.reject(new Error('network down')));

	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');

	const view = render(RefreshButton, {
		loading: false,
		loadedAtMilliseconds: firstMs,
		onrefresh
	});

	await fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
	expect(onrefresh).toHaveBeenCalledTimes(1);
	await Promise.resolve();

	await view.rerender({ loading: false, loadedAtMilliseconds: secondMs, onrefresh });
	expect(status.textContent).toBe('');
});

test('Loadable skips initial mount and announces refreshes and empty states', async () => {
	const rowsSnippet = createRawSnippet<[readonly string[]]>((getRows) => ({
		render: () => `<p>${getRows().join(', ')}</p>`
	}));
	const load = vi
		.fn<(signal: AbortSignal) => Promise<readonly string[]>>()
		.mockResolvedValueOnce(['alpha'])
		.mockResolvedValueOnce(['alpha', 'beta'])
		.mockResolvedValueOnce([])
		.mockRejectedValueOnce(new Error('network down'));
	const of = new Loaded(load);

	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(
		Loadable as Component<{
			of: Loaded<readonly string[]>;
			what: string;
			empty?: (data: readonly string[]) => boolean;
			nothing?: string;
			status?: (data: readonly string[]) => string | null;
			children: Snippet<[readonly string[]]>;
		}>,
		{
			of,
			what: 'items',
			empty: (rows) => rows.length === 0,
			nothing: 'No items match.',
			status: (rows) => `Showing ${rows.length} items.`,
			children: rowsSnippet
		}
	);

	await of.refresh();
	await screen.findByText('alpha');
	expect(status.textContent).toBe('');

	await of.refresh();
	await waitFor(() => expect(status.textContent).toBe('Showing 2 items.'));

	await of.refresh();
	await waitFor(() => expect(status.textContent).toBe('No items match.'));

	flushSync(() => notice.hush());
	await of.refresh();
	await screen.findByText(/Could not load items\./);
	expect(status.textContent).toBe('');
});

test('Loadable announces initial load when announceInitial is true', async () => {
	const rowsSnippet = createRawSnippet<[readonly string[]]>((getRows) => ({
		render: () => `<p>${getRows().join(', ')}</p>`
	}));
	const of = new Loaded(async () => ['alpha', 'beta']);

	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(
		Loadable as Component<{
			of: Loaded<readonly string[]>;
			what: string;
			status?: (data: readonly string[]) => string | null;
			announceInitial?: boolean;
			children: Snippet<[readonly string[]]>;
		}>,
		{
			of,
			what: 'items',
			status: (rows) => `Showing ${rows.length} items.`,
			announceInitial: true,
			children: rowsSnippet
		}
	);

	await of.refresh();
	await waitFor(() => expect(status.textContent).toBe('Showing 2 items.'));
});

test('Loadable announces pre-loaded initial data when announceInitial is true', async () => {
	const rowsSnippet = createRawSnippet<[readonly string[]]>((getRows) => ({
		render: () => `<p>${getRows().join(', ')}</p>`
	}));
	const of = new Loaded(async () => ['alpha', 'beta']);
	await of.refresh();

	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(
		Loadable as Component<{
			of: Loaded<readonly string[]>;
			what: string;
			status?: (data: readonly string[]) => string | null;
			announceInitial?: boolean;
			children: Snippet<[readonly string[]]>;
		}>,
		{
			of,
			what: 'items',
			status: (rows) => `Showing ${rows.length} items.`,
			announceInitial: true,
			children: rowsSnippet
		}
	);

	await waitFor(() => expect(status.textContent).toBe('Showing 2 items.'));
});

test('Loadable skips refreshSilently and ignores blank status messages', async () => {
	const rowsSnippet = createRawSnippet<[readonly string[]]>((getRows) => ({
		render: () => `<p>${getRows().join(', ')}</p>`
	}));
	const load = vi
		.fn<(signal: AbortSignal) => Promise<readonly string[]>>()
		.mockResolvedValueOnce(['alpha'])
		.mockResolvedValueOnce(['beta'])
		.mockResolvedValueOnce(['gamma']);
	const of = new Loaded(load);
	const announce = vi.spyOn(notice, 'announce');

	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(
		Loadable as Component<{
			of: Loaded<readonly string[]>;
			what: string;
			status?: (data: readonly string[]) => string | null;
			children: Snippet<[readonly string[]]>;
		}>,
		{
			of,
			what: 'items',
			status: (rows) => (rows[0] === 'gamma' ? '   ' : `Showing ${rows.length} items.`),
			children: rowsSnippet
		}
	);

	await of.refresh();
	await screen.findByText('alpha');
	expect(announce).not.toHaveBeenCalled();

	await of.refreshSilently();
	flushSync();
	expect(of.data).toEqual(['beta']);
	expect(announce).not.toHaveBeenCalled();
	expect(status.textContent).toBe('');

	await of.refresh();
	flushSync();
	expect(of.data).toEqual(['gamma']);
	expect(announce).not.toHaveBeenCalled();
	expect(status.textContent).toBe('');
});

test('Admins recovery after an initial failure announces once', async () => {
	const listAdmins = vi
		.fn()
		.mockImplementationOnce(() => unavailable())
		.mockResolvedValueOnce({
			admins: [
				{ publicId: OTHER, email: 'b***@example.com', createdAt: at('2026-01-02T00:00:00Z') }
			]
		});

	const announce = vi.spyOn(notice, 'announce');
	await signedIn(['ListAdmins'], { listAdmins });
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(Admins);

	await screen.findByText(/Could not load admins\./);
	await press('Refresh');
	await waitFor(() => expect(status.textContent).toBe('Showing 1 admin.'));
	expect(announce).toHaveBeenCalledTimes(1);
});

test('Loadable does not duplicate MoreRows announcements during pagination', async () => {
	const pageSnippet = createRawSnippet<[Page<string, string>]>((getPage) => ({
		render: () => `<p>${getPage().rows.join(', ')}</p>`
	}));
	const fetch = vi
		.fn<(after: string | undefined, signal: AbortSignal) => Promise<Page<string, string>>>()
		.mockResolvedValueOnce({ rows: ['a'], next: 'c2' })
		.mockResolvedValueOnce({ rows: ['b'], next: undefined });
	const paged = new Paged(fetch);
	const announce = vi.spyOn(notice, 'announce');

	await signedIn([]);
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(
		Loadable as Component<{
			of: Loaded<Page<string, string>>;
			what: string;
			status?: (page: Page<string, string>) => string | null;
			children: Snippet<[Page<string, string>]>;
		}>,
		{
			of: paged.first,
			what: 'rows',
			status: (page) => `Showing ${page.rows.length} rows.`,
			children: pageSnippet
		}
	);
	render(MoreRows as Component<{ of: Paged<string, string> }>, { of: paged });

	await paged.refresh();
	await screen.findByText('a');
	expect(announce).not.toHaveBeenCalled();

	await press('Load more');
	await waitFor(() => expect(status.textContent).toBe('Loaded 1 more row. End of list.'));
	expect(announce).toHaveBeenCalledTimes(1);
	expect(announce).toHaveBeenCalledWith({
		tone: 'good',
		text: 'Loaded 1 more row. End of list.'
	});
});

test('Admins Only active toggle announces counts and empty state', async () => {
	const listAdmins = vi
		.fn()
		.mockResolvedValueOnce({
			admins: [{ publicId: ME, email: 'a***@example.com', createdAt: at('2026-01-01T00:00:00Z') }],
			nextAfter: 1n
		})
		.mockResolvedValueOnce({
			admins: [
				{ publicId: OTHER, email: 'b***@example.com', createdAt: at('2026-01-02T00:00:00Z') }
			],
			nextAfter: undefined
		})
		.mockResolvedValueOnce({
			admins: [
				{ publicId: ME, email: 'a***@example.com', createdAt: at('2026-01-01T00:00:00Z') },
				{ publicId: OTHER, email: 'b***@example.com', createdAt: at('2026-01-02T00:00:00Z') }
			],
			nextAfter: undefined
		})
		.mockResolvedValueOnce({ admins: [], nextAfter: undefined });

	const announce = vi.spyOn(notice, 'announce');
	await signedIn(['ListAdmins'], { listAdmins });
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(Admins);

	await screen.findByText('a***@example.com');
	expect(status.textContent).toBe('');

	await press('Load more');
	await screen.findByText('b***@example.com');
	await waitFor(() => expect(status.textContent).toBe('Loaded 1 more row. End of list.'));
	expect(announce).toHaveBeenCalledTimes(1);

	const checkbox = screen.getByLabelText<HTMLInputElement>('Only active');
	checkbox.focus();
	await fireEvent.click(checkbox);
	await waitFor(() => expect(status.textContent).toBe('Showing 2 admins.'));
	expect(document.activeElement).toBe(checkbox);

	await fireEvent.click(checkbox);
	await waitFor(() => expect(status.textContent).toBe('No admin matches.'));
	expect(document.activeElement).toBe(checkbox);
});

test('Melts persistent status region announces stuck melts on load and refresh', async () => {
	const firstLoad = Promise.withResolvers<{ melts: unknown[] }>();
	const listPendingMelts = vi
		.fn()
		.mockReturnValueOnce(firstLoad.promise)
		.mockResolvedValueOnce({
			melts: [
				{
					id: 42n,
					amount: 5000n,
					feeReserve: 50n,
					paymentHash: 'a'.repeat(64),
					payMessageId: 101n,
					outboxState: OutboxState.DEAD
				},
				{
					id: 43n,
					amount: 6000n,
					feeReserve: 60n,
					paymentHash: 'b'.repeat(64),
					payMessageId: 102n,
					outboxState: OutboxState.EXPIRED
				}
			]
		});

	await signedIn(['ListPendingMelts'], { listPendingMelts });
	const view = render(Melts);
	const statusRegion = view.container.querySelector('[role="status"][aria-atomic="true"]');
	expect(statusRegion).not.toBeNull();
	expect(statusRegion?.textContent?.trim()).toBe('');

	firstLoad.resolve({
		melts: [
			{
				id: 42n,
				amount: 5000n,
				feeReserve: 50n,
				paymentHash: 'a'.repeat(64),
				payMessageId: 101n,
				outboxState: OutboxState.DEAD
			}
		]
	});
	await waitFor(() =>
		expect(statusRegion?.textContent?.trim()).toBe(
			'1 melt may need you. Look up the payment in LND first.'
		)
	);
	expect(view.container.querySelector('[role="status"][aria-atomic="true"]')).toBe(statusRegion);

	await press('Refresh');
	await waitFor(() =>
		expect(statusRegion?.textContent?.trim()).toBe(
			'2 melts may need you. Look up the payment in LND first.'
		)
	);
	expect(view.container.querySelector('[role="status"][aria-atomic="true"]')).toBe(statusRegion);
});

test('Logs search, clear, and Load more announce counts without duplicate speech', async () => {
	const listAdminLogs = vi
		.fn()
		.mockResolvedValueOnce({
			logs: [{ id: 10n, method: methodPath('SignOut'), responseCode: 0 }],
			nextBefore: 10n
		})
		.mockResolvedValueOnce({
			logs: [{ id: 9n, method: methodPath('SignIn'), responseCode: 0 }],
			nextBefore: undefined
		})
		.mockResolvedValueOnce({
			logs: [
				{ id: 11n, method: methodPath('SignOut'), responseCode: 0 },
				{ id: 12n, method: methodPath('SignOut'), responseCode: 0 }
			],
			nextBefore: undefined
		})
		.mockResolvedValueOnce({ logs: [], nextBefore: undefined });

	const announce = vi.spyOn(notice, 'announce');
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(Logs);

	await screen.findByRole('button', { name: 'Load more' });
	expect(status.textContent).toBe('');

	await press('Load more');
	await waitFor(() => expect(status.textContent).toBe('Loaded 1 more row. End of list.'));
	expect(announce).toHaveBeenCalledTimes(1);

	const form = screen.getByRole('form', { name: 'Search the logs' });
	const adminInput = within(form).getByLabelText('Admin ID');
	await type('Admin ID', ME, form);
	adminInput.focus();
	await submit(form.parentElement ?? document.body);
	await waitFor(() => expect(status.textContent).toBe('Showing 2 log entries.'));
	expect(document.activeElement).toBe(adminInput);

	const clearButton = within(form).getByRole('button', { name: 'Clear' });
	clearButton.focus();
	await fireEvent.click(clearButton);
	await waitFor(() => expect(status.textContent).toBe('No call matches. Try a wider search.'));
	expect(document.activeElement).toBe(clearButton);
});

test('MCP calls search, clear, and Load more announce without duplicate speech', async () => {
	const call = (id: bigint, tool: string) => ({
		id,
		tokenPublicId: '01955555-5555-7555-8555-555555555555',
		tokenName: 'ops',
		adminPublicId: ME,
		tool,
		arguments: new Uint8Array(),
		at: at('2026-12-27T02:54:00Z'),
		outcome: { kind: { case: 'answered' as const, value: {} } }
	});
	const listMcpCalls = vi
		.fn()
		.mockResolvedValueOnce({ calls: [call(10n, 'get_solvency')], nextBefore: 10n })
		.mockResolvedValueOnce({ calls: [call(9n, 'list_keysets')], nextBefore: undefined })
		.mockResolvedValueOnce({ calls: [call(11n, 'get_controls')], nextBefore: undefined })
		.mockResolvedValueOnce({ calls: [], nextBefore: undefined });

	const announce = vi.spyOn(notice, 'announce');
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(McpCalls);

	const table = await screen.findByRole('table');
	expect(within(table).getByText('get_solvency')).toBeTruthy();
	expect(status.textContent).toBe('');

	await press('Load more');
	await within(table).findByText('list_keysets');
	await waitFor(() => expect(status.textContent).toBe('Loaded 1 more row. End of list.'));
	expect(announce).toHaveBeenCalledTimes(1);

	const form = screen.getByRole('form', { name: 'Search MCP calls' });
	const toolSelect = within(form).getByLabelText('Tool');
	await choose('Tool', 'get_controls', form);
	toolSelect.focus();
	await submit(form.parentElement ?? document.body);
	await waitFor(() => expect(status.textContent).toBe('Showing 1 MCP call.'));
	expect(document.activeElement).toBe(toolSelect);

	const clearButton = within(form).getByRole('button', { name: 'Clear' });
	clearButton.focus();
	await fireEvent.click(clearButton);
	await waitFor(() => expect(status.textContent).toBe('No MCP call matches. Try a wider search.'));
	expect(document.activeElement).toBe(clearButton);
});
