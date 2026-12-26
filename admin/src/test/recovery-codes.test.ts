import { fireEvent, render, screen } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import RecoveryCodes from '#lib/components/RecoveryCodes.svelte';
import { cancels } from './navigation.ts';
import { press } from './page.ts';

function show() {
	const onsaved = vi.fn();
	const { unmount } = render(RecoveryCodes, { codes: ['aaaa-bbbb', 'cccc-dddd'], onsaved });
	return { onsaved, unmount };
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
