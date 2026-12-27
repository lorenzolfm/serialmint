import { timestampFromMs } from '@bufbuild/protobuf/wkt';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { createRawSnippet, flushSync } from 'svelte';
import { expect, test, vi } from 'vitest';
import Frame from '#lib/components/Frame.svelte';
import Identifier from '#lib/components/Identifier.svelte';
import RefreshButton from '#lib/components/RefreshButton.svelte';
import { dateTime } from '#lib/format.ts';
import { notice } from '#lib/state/notice.svelte.ts';
import Admins from '../routes/admins/+page.svelte';
import { signedIn, unavailable } from './backend.ts';
import { press } from './page.ts';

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

test('Admins refresh announces updates without duplicating initial or failed loads', async () => {
	const firstMs = Date.UTC(2026, 11, 26, 10, 0, 0);
	const secondMs = Date.UTC(2026, 11, 26, 10, 5, 0);
	const now = vi.spyOn(Date, 'now').mockReturnValue(firstMs);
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
	expect(status.textContent).toBe(`Updated ${dateTime(timestampFromMs(secondMs))}.`);

	flushSync(() => notice.hush());
	await fireEvent.click(button);
	await screen.findByText(/Could not load admins\./);
	expect(status.textContent).toBe('');
});

test('RefreshButton announces recovery after an initial load fails', async () => {
	const recoveredMs = Date.UTC(2026, 11, 26, 10, 10, 0);
	const now = vi.spyOn(Date, 'now').mockReturnValue(recoveredMs);
	const listAdmins = vi
		.fn()
		.mockImplementationOnce(() => unavailable())
		.mockResolvedValueOnce({ admins: [] });

	await signedIn(['ListAdmins'], { listAdmins });
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(Admins);

	await screen.findByText(/Could not load admins\./);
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
	const now = vi.spyOn(Date, 'now').mockReturnValue(firstMs);
	const listAdmins = vi
		.fn()
		.mockResolvedValueOnce({ admins: [] })
		.mockImplementationOnce(() => unavailable())
		.mockResolvedValueOnce({ admins: [] });

	await signedIn(['ListAdmins'], { listAdmins });
	render(Frame, { children });
	const status = screen.getByRole('status');
	render(Admins);

	const button = await screen.findByRole<HTMLButtonElement>('button', { name: 'Refresh' });
	await fireEvent.click(button);
	await screen.findByText(/Could not load admins\./);
	expect(status.textContent).toBe('');

	now.mockReturnValue(laterMs);
	await fireEvent.click(screen.getByLabelText('Only active'));
	await waitFor(() => expect(listAdmins).toHaveBeenCalledTimes(3));
	await waitFor(() => expect(button.getAttribute('aria-disabled')).toBeNull());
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
