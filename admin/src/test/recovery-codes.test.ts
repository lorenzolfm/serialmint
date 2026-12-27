import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import { expect, test, vi } from 'vitest';
import Frame from '#lib/components/Frame.svelte';
import RecoveryCodes from '#lib/components/RecoveryCodes.svelte';
import { notice } from '#lib/state/notice.svelte.ts';
import { signedIn } from './backend.ts';
import { cancels } from './navigation.ts';
import { press } from './page.ts';

const frameBody = createRawSnippet(() => ({ render: () => '<p>Inside</p>' }));

function show() {
	const onsaved = vi.fn();
	const { component, unmount } = render(RecoveryCodes, {
		codes: ['aaaa-bbbb', 'cccc-dddd'],
		onsaved
	});
	return { component, onsaved, unmount };
}

test('all the codes are copied, one on each line', async () => {
	const writeText = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
	show();
	await press('Copy all');
	expect(writeText).toHaveBeenCalledExactlyOnceWith('aaaa-bbbb\ncccc-dddd');
	await fireEvent.blur(await screen.findByRole('button', { name: 'Copied' }));
	expect(screen.getByRole('button', { name: 'Copy all' })).toBeTruthy();
});

test('a failed copy is told and keeps the codes until a copy works', async () => {
	const writeText = vi.spyOn(navigator.clipboard, 'writeText');
	writeText.mockRejectedValueOnce(new Error('denied')).mockResolvedValueOnce();
	show();
	await press('Copy all');
	expect((await screen.findByRole('alert')).textContent).toContain('Could not copy');
	await fireEvent.blur(screen.getByRole('button', { name: 'Copy all' }));
	expect(screen.getByRole('alert')).toBeTruthy();
	expect(screen.getByText('aaaa-bbbb')).toBeTruthy();
	await press('Copy all');
	await screen.findByRole('button', { name: 'Copied' });
	expect(screen.queryByRole('alert')).toBeNull();
});

test('the codes are downloaded as a text file', async () => {
	const createObjectURL = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:codes');
	const revokeObjectURL = vi.spyOn(URL, 'revokeObjectURL').mockReturnValue();
	const links: HTMLAnchorElement[] = [];
	vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (
		this: HTMLAnchorElement
	) {
		links.push(this);
	});
	show();
	await press('Download .txt');
	const blob = createObjectURL.mock.calls[0]?.[0] as Blob;
	expect(blob.type).toBe('text/plain');
	expect(await blob.text()).toBe('aaaa-bbbb\ncccc-dddd\n');
	expect(links.map(({ href, download }) => ({ href, download }))).toEqual([
		{ href: 'blob:codes', download: 'serialmint-recovery-codes.txt' }
	]);
	expect(revokeObjectURL).toHaveBeenCalledExactlyOnceWith('blob:codes');
});

test('leaving inside the admin asks first, for as long as the codes are shown', () => {
	const confirm = vi.fn(() => false);
	vi.stubGlobal('confirm', confirm);
	const { unmount } = show();
	expect(cancels('link')).toBe(true);
	confirm.mockReturnValue(true);
	expect(cancels('link')).toBe(false);
	expect(confirm).toHaveBeenCalledTimes(2);
	unmount();
	expect(cancels('link')).toBe(false);
	expect(confirm).toHaveBeenCalledTimes(2);
});

test('unloading the page leaves the question to the browser', () => {
	const confirm = vi.fn(() => true);
	vi.stubGlobal('confirm', confirm);
	show();
	expect(cancels('leave')).toBe(true);
	expect(confirm).not.toHaveBeenCalled();
});

test('saving the codes is told once', async () => {
	const { onsaved } = show();
	await press('I saved them');
	expect(onsaved).toHaveBeenCalledOnce();
});

test('copying announces through Frame status region and replaces its node on repeat', async () => {
	const writeText = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
	await signedIn([]);
	render(Frame, { children: frameBody });
	show();

	expect(screen.getAllByRole('status')).toHaveLength(1);
	const status = screen.getByRole('status');
	expect(status.classList.contains('hush')).toBe(true);
	expect(status.getAttribute('aria-atomic')).toBe('true');
	expect(status.textContent).toBe('');

	await press('Copy all');
	const copied = await screen.findByRole('button', { name: 'Copied' });
	expect(writeText).toHaveBeenCalledTimes(1);
	expect(screen.getAllByRole('status')).toHaveLength(1);
	const first = status.firstElementChild;
	expect(first?.textContent).toBe('Recovery codes copied.');
	expect(notice.told).toBeNull();

	await fireEvent.click(copied);
	await waitFor(() => expect(status.firstElementChild).not.toBe(first));
	expect(status.textContent).toBe('Recovery codes copied.');
	expect(first?.isConnected).toBe(false);
	expect(notice.told).toBeNull();

	await fireEvent.blur(screen.getByRole('button', { name: 'Copied' }));
	expect(screen.getByRole('button', { name: 'Copy all' })).toBeTruthy();
});

test('a stale copy failure cannot overwrite a newer copy success', async () => {
	let failFirst: (reason?: unknown) => void = () => {};
	let succeedSecond = () => {};
	vi.spyOn(navigator.clipboard, 'writeText')
		.mockReturnValueOnce(new Promise<void>((_, reject) => (failFirst = reject)))
		.mockReturnValueOnce(new Promise<void>((resolve) => (succeedSecond = resolve)));
	show();

	await press('Copy all');
	await press('Copy all');
	succeedSecond();
	await screen.findByRole('button', { name: 'Copied' });
	expect(notice.spoken).toEqual({ tone: 'good', text: 'Recovery codes copied.' });

	failFirst(new Error('denied'));
	await new Promise((resolve) => setTimeout(resolve));
	expect(screen.getByRole('button', { name: 'Copied' })).toBeTruthy();
	expect(screen.queryByRole('alert')).toBeNull();
});

test('unmounting suppresses an in-flight copy announcement', async () => {
	let succeed = () => {};
	vi.spyOn(navigator.clipboard, 'writeText').mockReturnValueOnce(
		new Promise<void>((resolve) => (succeed = resolve))
	);
	const { unmount } = show();

	await press('Copy all');
	unmount();
	succeed();
	await new Promise((resolve) => setTimeout(resolve));
	expect(notice.spoken).toBeNull();
});

test('focus moves keyboard focus to the warning banner', () => {
	const { component } = show();
	component.focus();
	const active = document.activeElement;
	expect(active?.getAttribute('tabindex')).toBe('-1');
	expect(active?.textContent).toContain('Save these recovery codes now.');
});
