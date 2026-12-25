import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { createRawSnippet, flushSync } from 'svelte';
import { expect, test, vi } from 'vitest';
import Frame from '#lib/components/Frame.svelte';
import Identifier from '#lib/components/Identifier.svelte';
import { notice } from '#lib/state/notice.svelte.ts';
import { signedIn } from './backend.ts';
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

test('repeated announcements clear and re-insert text, cancelling stale timers', async () => {
	vi.useFakeTimers();
	try {
		await signedIn([]);
		render(Frame, { children });

		const status = screen.getByRole('status');

		flushSync(() => notice.announce('Copied keyset ID'));
		expect(status.textContent).toBe('Copied keyset ID');

		flushSync(() => notice.announce('Copied keyset ID'));
		expect(status.textContent).toBe('');

		vi.advanceTimersByTime(0);
		flushSync();
		expect(status.textContent).toBe('Copied keyset ID');

		flushSync(() => notice.announce('Copied keyset ID'));
		expect(status.textContent).toBe('');

		flushSync(() => notice.announce('Copied admin ID'));
		expect(status.textContent).toBe('Copied admin ID');

		vi.advanceTimersByTime(0);
		flushSync();
		expect(status.textContent).toBe('Copied admin ID');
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

test('Identifier re-announces repeated copies and reports clipboard failures', async () => {
	let fail = false;
	stubClipboard(() => (fail ? Promise.reject(new Error('denied')) : Promise.resolve()));
	await signedIn([]);
	render(Frame, { children });
	render(Identifier, { value: '009a1f293253e41e', label: 'keyset ID' });

	const status = screen.getByRole('status');
	const button = screen.getByRole('button', { name: 'Copy keyset ID' });

	await fireEvent.click(button);
	await waitFor(() => expect(status.textContent).toBe('Copied keyset ID'));

	await fireEvent.click(button);
	await waitFor(() => expect(status.textContent).toBe('Copied keyset ID'));

	fail = true;
	await fireEvent.click(button);
	await waitFor(() => expect(status.textContent).toBe('Could not copy keyset ID.'));
	expect(screen.getByRole('button', { name: 'Copy keyset ID' })).toBe(button);
});

test('multiple Identifiers share one persistent status and alert live region', async () => {
	await signedIn([]);
	render(Frame, { children });
	render(Identifier, { value: '009a1f293253e41e', label: 'first keyset ID' });
	render(Identifier, { value: '00b1c2d3e4f5a6b7', label: 'second keyset ID' });

	expect(screen.getAllByRole('status')).toHaveLength(1);
	expect(screen.getAllByRole('alert')).toHaveLength(1);
});
