import { Code, ConnectError } from '@connectrpc/connect';
import { render, screen, waitFor } from '@testing-library/svelte';
import type { Component } from 'svelte';
import { describe, expect, test, vi } from 'vitest';
import MoreRows from '#lib/components/MoreRows.svelte';
import { Paged } from '#lib/state/loaded.svelte.ts';
import type { Page } from '#lib/state/loaded.svelte.ts';
import Admins from '../routes/admins/+page.svelte';
import { at, signedIn, unavailable } from './backend.ts';
import { press, tick } from './page.ts';

vi.mock('$app/state', () => ({ page: { url: new URL('http://localhost/admins') } }));

interface Deferred<T> {
	readonly promise: Promise<T>;
	readonly resolve: (value: T) => void;
	readonly reject: (reason?: unknown) => void;
}

function deferred<T>(): Deferred<T> {
	let resolve: (value: T) => void = () => {};
	let reject: (reason?: unknown) => void = () => {};
	const promise = new Promise<T>((ok, fail) => {
		resolve = ok;
		reject = fail;
	});
	return { promise, resolve, reject };
}

describe('Paged', () => {
	test('next fetches only the next cursor without toggling first.loading', async () => {
		const page2 = deferred<Page<string, string>>();
		const fetch = vi
			.fn<(after: string | undefined, signal: AbortSignal) => Promise<Page<string, string>>>()
			.mockResolvedValueOnce({ rows: ['a', 'b'], next: 'c2' })
			.mockReturnValueOnce(page2.promise);

		const paged = new Paged(fetch);
		await paged.refresh();
		expect(paged.rows).toEqual(['a', 'b']);
		expect(paged.hasNext).toBe(true);
		expect(paged.canLoadMore).toBe(true);
		expect(paged.first.loading).toBe(false);
		expect(paged.more).toEqual({ kind: 'idle' });

		const loadingNext = paged.next();
		expect(paged.more).toEqual({ kind: 'loading' });
		expect(paged.canLoadMore).toBe(false);
		expect(paged.first.loading).toBe(false);
		expect(fetch).toHaveBeenCalledTimes(2);
		expect(fetch.mock.calls[1]?.[0]).toBe('c2');

		await paged.next();
		expect(fetch).toHaveBeenCalledTimes(2);

		page2.resolve({ rows: ['c'], next: undefined });
		await loadingNext;

		expect(paged.more).toEqual({ kind: 'idle' });
		expect(paged.first.loading).toBe(false);
		expect(paged.first.error).toBeNull();
		expect(paged.rows).toEqual(['a', 'b', 'c']);
		expect(paged.hasNext).toBe(false);
		expect(paged.canLoadMore).toBe(false);

		await paged.next();
		expect(fetch).toHaveBeenCalledTimes(2);
	});

	test('next does nothing while first.loading is true', async () => {
		const page1 = deferred<Page<string, string>>();
		const fetch = vi
			.fn<(after: string | undefined, signal: AbortSignal) => Promise<Page<string, string>>>()
			.mockResolvedValueOnce({ rows: ['a'], next: 'c2' })
			.mockReturnValueOnce(page1.promise);

		const paged = new Paged(fetch);
		await paged.refresh();

		const refreshing = paged.refresh();
		expect(paged.first.loading).toBe(true);
		expect(paged.canLoadMore).toBe(false);
		await paged.next();
		expect(fetch).toHaveBeenCalledTimes(2);
		expect(paged.more).toEqual({ kind: 'idle' });

		page1.resolve({ rows: ['a2'], next: 'c3' });
		await refreshing;
	});

	test('next does nothing while first.error is non-null after a failed refresh', async () => {
		const fetch = vi
			.fn<(after: string | undefined, signal: AbortSignal) => Promise<Page<string, string>>>()
			.mockResolvedValueOnce({ rows: ['a'], next: 'c2' })
			.mockRejectedValueOnce(new ConnectError('refresh failed', Code.Unavailable));

		const paged = new Paged(fetch);
		await paged.refresh();
		await paged.refresh();

		expect(paged.first.error).toBe('The admin API is unavailable: refresh failed.');
		expect(paged.hasNext).toBe(true);
		expect(paged.canLoadMore).toBe(false);

		await paged.next();
		expect(fetch).toHaveBeenCalledTimes(2);
		expect(paged.more).toEqual({ kind: 'idle' });
		expect(paged.rows).toEqual(['a']);
	});

	test('failed next sets failed state and retry fetches only the failed cursor', async () => {
		const fetch = vi
			.fn<(after: string | undefined, signal: AbortSignal) => Promise<Page<string, string>>>()
			.mockResolvedValueOnce({ rows: ['row-1'], next: 'cursor-2' })
			.mockRejectedValueOnce(new ConnectError('backend unreachable', Code.Unavailable))
			.mockResolvedValueOnce({ rows: ['row-2'], next: undefined });

		const paged = new Paged(fetch);
		await paged.refresh();

		await paged.next();
		expect(paged.more).toEqual({
			kind: 'failed',
			message: 'The admin API is unavailable: backend unreachable.'
		});
		expect(paged.canLoadMore).toBe(true);
		expect(paged.first.error).toBeNull();
		expect(paged.first.loading).toBe(false);
		expect(paged.rows).toEqual(['row-1']);
		expect(paged.hasNext).toBe(true);

		await paged.next();
		expect(fetch).toHaveBeenCalledTimes(3);
		expect(fetch.mock.calls[2]?.[0]).toBe('cursor-2');
		expect(paged.more).toEqual({ kind: 'idle' });
		expect(paged.rows).toEqual(['row-1', 'row-2']);
		expect(paged.hasNext).toBe(false);
	});

	test('refresh aborts in-flight next, clears more state, and reloads page one', async () => {
		const inflight = deferred<Page<string, string>>();
		const signals: AbortSignal[] = [];
		const fetch = vi.fn((after: string | undefined, signal: AbortSignal) => {
			void after;
			signals.push(signal);
			if (signals.length === 1) {
				return Promise.resolve({ rows: ['p1'], next: 'c2' });
			}
			if (signals.length === 2) {
				return inflight.promise;
			}
			return Promise.resolve({ rows: ['fresh'], next: undefined });
		});

		const paged = new Paged(fetch);
		await paged.refresh();

		const loadingNext = paged.next();
		expect(paged.more).toEqual({ kind: 'loading' });
		expect(signals[1]?.aborted).toBe(false);

		const refreshing = paged.refresh();
		expect(signals[1]?.aborted).toBe(true);
		expect(paged.more).toEqual({ kind: 'idle' });

		inflight.resolve({ rows: ['stale'], next: 'c3' });
		await Promise.all([loadingNext, refreshing]);

		expect(fetch.mock.calls[2]?.[0]).toBeUndefined();
		expect(paged.rows).toEqual(['fresh']);
		expect(paged.hasNext).toBe(false);
		expect(paged.more).toEqual({ kind: 'idle' });
	});

	test('direct first.refresh also aborts in-flight next and resets more state', async () => {
		const inflight = deferred<Page<string, string>>();
		const signals: AbortSignal[] = [];
		const fetch = vi.fn((after: string | undefined, signal: AbortSignal) => {
			void after;
			signals.push(signal);
			if (signals.length === 1) return Promise.resolve({ rows: ['p1'], next: 'c2' });
			if (signals.length === 2) return inflight.promise;
			return Promise.resolve({ rows: ['direct-fresh'], next: undefined });
		});

		const paged = new Paged(fetch);
		await paged.refresh();

		const loadingNext = paged.next();
		const refreshing = paged.first.refresh();
		expect(signals[1]?.aborted).toBe(true);
		expect(paged.more).toEqual({ kind: 'idle' });

		inflight.resolve({ rows: ['stale'], next: 'c3' });
		await Promise.all([loadingNext, refreshing]);

		expect(paged.rows).toEqual(['direct-fresh']);
		expect(paged.more).toEqual({ kind: 'idle' });
	});

	test('refresh clears an existing failed state before reloading', async () => {
		const fetch = vi
			.fn<(after: string | undefined, signal: AbortSignal) => Promise<Page<string, string>>>()
			.mockResolvedValueOnce({ rows: ['p1'], next: 'c2' })
			.mockRejectedValueOnce(new ConnectError('temporary failure', Code.Unavailable))
			.mockResolvedValueOnce({ rows: ['p1-reloaded'], next: undefined });

		const paged = new Paged(fetch);
		await paged.refresh();
		await paged.next();
		expect(paged.more).toEqual({
			kind: 'failed',
			message: 'The admin API is unavailable: temporary failure.'
		});

		await paged.refresh();
		expect(paged.more).toEqual({ kind: 'idle' });
		expect(paged.rows).toEqual(['p1-reloaded']);
	});

	test('next ignores response if snapshot changed while in flight', async () => {
		const page2 = deferred<Page<string, string>>();
		const fetch = vi
			.fn<(after: string | undefined, signal: AbortSignal) => Promise<Page<string, string>>>()
			.mockResolvedValueOnce({ rows: ['p1'], next: 'c2' })
			.mockReturnValueOnce(page2.promise);

		const paged = new Paged(fetch);
		await paged.refresh();

		const loadingNext = paged.next();
		paged.first.snapshot = {
			data: { rows: ['replaced'], next: 'c9' },
			loadedAtMilliseconds: Date.now()
		};

		page2.resolve({ rows: ['stale-p2'], next: undefined });
		await loadingNext;

		expect(paged.rows).toEqual(['replaced']);
		expect(paged.more).toEqual({ kind: 'idle' });
		expect(paged.canLoadMore).toBe(true);
	});

	test('stop aborts requests, resets more to idle, and leaves next usable', async () => {
		const page2 = deferred<Page<string, string>>();
		const page3 = deferred<Page<string, string>>();
		const signals: AbortSignal[] = [];
		const fetch = vi.fn((after: string | undefined, signal: AbortSignal) => {
			void after;
			signals.push(signal);
			if (signals.length === 1) return Promise.resolve({ rows: ['p1'], next: 'c2' });
			if (signals.length === 2) return page2.promise;
			if (signals.length === 3) return Promise.resolve({ rows: ['p2'], next: undefined });
			return page3.promise;
		});

		const paged = new Paged(fetch);
		await paged.refresh();

		const nextRun = paged.next();
		expect(signals[1]?.aborted).toBe(false);
		expect(paged.more).toEqual({ kind: 'loading' });
		paged.stop();
		expect(signals[0]?.aborted).toBe(true);
		expect(signals[1]?.aborted).toBe(true);
		expect(paged.more).toEqual({ kind: 'idle' });

		page2.reject(new ConnectError('should be ignored', Code.Unavailable));
		await nextRun;
		expect(paged.more).toEqual({ kind: 'idle' });
		expect(paged.rows).toEqual(['p1']);

		await paged.next();
		expect(paged.rows).toEqual(['p1', 'p2']);

		const refreshRun = paged.refresh();
		paged.stop();
		expect(signals[3]?.aborted).toBe(true);
		page3.resolve({ rows: ['stale'], next: undefined });
		await refreshRun;
		expect(paged.rows).toEqual(['p1', 'p2']);
	});
});

describe('MoreRows and Loadable integration', () => {
	test('MoreRows renders inline error alert and disables button during loading', async () => {
		const page2 = deferred<Page<string, string>>();
		const fetch = vi
			.fn<(after: string | undefined, signal: AbortSignal) => Promise<Page<string, string>>>()
			.mockResolvedValueOnce({ rows: ['a'], next: 'c2' })
			.mockRejectedValueOnce(new ConnectError('network glitch', Code.Unavailable))
			.mockReturnValueOnce(page2.promise);

		const paged = new Paged(fetch);
		await paged.refresh();
		render(MoreRows as Component<{ of: Paged<string, string> }>, { of: paged });

		const loadMore = screen.getByRole('button', { name: 'Load more' });
		expect(loadMore).toHaveProperty('disabled', false);

		await press('Load more');
		const alert = await screen.findByRole('alert');
		expect(alert.className).toContain('banner');
		expect(alert.className).toContain('bad');
		expect(alert.className).toContain('between');
		expect(alert.className).toContain('more-error');
		expect(alert.textContent).toContain(
			'Could not load more rows. The admin API is unavailable: network glitch.'
		);

		const retryButton = screen.getByRole('button', { name: 'Try again' });
		expect(retryButton.className).toContain('compact');
		expect(retryButton).toHaveProperty('disabled', false);

		await press('Try again');
		expect(screen.queryByRole('alert')).toBeNull();
		const loadingButton = screen.getByRole('button', { name: 'Loading more…' });
		expect(loadingButton).toHaveProperty('disabled', true);

		page2.resolve({ rows: ['b'], next: undefined });
		await waitFor(() => expect(screen.queryByRole('button')).toBeNull());
	});

	test('Admins route keeps rows crisp during Load more and retries inline on failure', async () => {
		const page2 = deferred<{ admins: ReturnType<typeof makeAdmin>[]; nextAfter?: bigint }>();
		const page2Retry = deferred<{ admins: ReturnType<typeof makeAdmin>[]; nextAfter?: bigint }>();
		const listAdmins = vi.fn((req: { after?: bigint; activeOnly?: boolean }) => {
			if (req.after === undefined && req.activeOnly) {
				return Promise.resolve({
					admins: [makeAdmin('1'.repeat(32), 'first@example.com')],
					nextAfter: 10n
				});
			}
			if (req.after === 10n && listAdmins.mock.calls.length === 2) {
				return page2.promise;
			}
			if (req.after === 10n && listAdmins.mock.calls.length === 3) {
				return page2Retry.promise;
			}
			return Promise.resolve({
				admins: [makeAdmin('3'.repeat(32), 'all@example.com')],
				nextAfter: undefined
			});
		});

		await signedIn(['ListAdmins'], { listAdmins });
		const { container } = render(Admins);

		expect(await screen.findByText('f***@example.com')).toBeTruthy();
		const held = container.querySelector('.held');
		expect(held?.classList.contains('stale')).toBe(false);
		expect(held?.getAttribute('aria-busy')).toBe('false');

		await press('Load more');
		const loadingButton = screen.getByRole('button', { name: 'Loading more…' });
		expect(loadingButton).toHaveProperty('disabled', true);
		expect(held?.classList.contains('stale')).toBe(false);
		expect(held?.getAttribute('aria-busy')).toBe('false');

		page2.reject(new ConnectError('LND is down', Code.Unavailable));
		const alerts = await screen.findAllByRole('alert');
		expect(alerts).toHaveLength(1);
		expect(alerts[0]?.className).toContain('more-error');
		expect(alerts[0]?.textContent).toContain(
			'Could not load more rows. The admin API is unavailable: LND is down.'
		);
		expect(screen.getByText('f***@example.com')).toBeTruthy();

		await press('Try again');
		expect(screen.queryByRole('alert')).toBeNull();
		expect(held?.classList.contains('stale')).toBe(false);
		expect(held?.getAttribute('aria-busy')).toBe('false');

		page2Retry.resolve({
			admins: [makeAdmin('2'.repeat(32), 'second@example.com')],
			nextAfter: 20n
		});
		expect(await screen.findByText('s***@example.com')).toBeTruthy();
		expect(screen.getByText('f***@example.com')).toBeTruthy();
		expect(listAdmins).toHaveBeenCalledTimes(3);
		expect(listAdmins.mock.calls[2]?.[0]?.after).toBe(10n);

		await tick('Only active');
		expect(await screen.findByText('a***@example.com')).toBeTruthy();
		expect(screen.queryByText('f***@example.com')).toBeNull();
		expect(screen.queryByRole('alert')).toBeNull();
	});

	test('Admins route clears inline pagination error when full refresh is triggered', async () => {
		const listAdmins = vi.fn((req: { after?: bigint; activeOnly?: boolean }) => {
			if (req.after === undefined && req.activeOnly) {
				return Promise.resolve({
					admins: [makeAdmin('1'.repeat(32), 'first@example.com')],
					nextAfter: 10n
				});
			}
			if (req.after === 10n) {
				unavailable();
			}
			return Promise.resolve({
				admins: [makeAdmin('4'.repeat(32), 'refreshed@example.com')],
				nextAfter: undefined
			});
		});

		await signedIn(['ListAdmins'], { listAdmins });
		render(Admins);

		expect(await screen.findByText('f***@example.com')).toBeTruthy();
		await press('Load more');
		expect((await screen.findByRole('alert')).textContent).toContain('Could not load more rows.');

		await tick('Only active');
		expect(await screen.findByText('r***@example.com')).toBeTruthy();
		expect(screen.queryByRole('alert')).toBeNull();
	});

	test('Admins route disables Load more after a failed filter refresh', async () => {
		const listAdmins = vi.fn((req: { after?: bigint; activeOnly?: boolean }) => {
			if (req.after === undefined && req.activeOnly) {
				return Promise.resolve({
					admins: [makeAdmin('1'.repeat(32), 'first@example.com')],
					nextAfter: 10n
				});
			}
			unavailable();
		});

		await signedIn(['ListAdmins'], { listAdmins });
		render(Admins);

		expect(await screen.findByText('f***@example.com')).toBeTruthy();
		expect(screen.getByRole('button', { name: 'Load more' })).toHaveProperty('disabled', false);

		await tick('Only active');
		expect((await screen.findByRole('alert')).textContent).toContain('Could not load admins.');
		expect(screen.getByRole('button', { name: 'Load more' })).toHaveProperty('disabled', true);
		expect(listAdmins).toHaveBeenCalledTimes(2);
	});
});

function makeAdmin(publicId: string, email: string) {
	return {
		publicId,
		email,
		createdAt: at('2026-01-01T00:00:00Z')
	};
}
