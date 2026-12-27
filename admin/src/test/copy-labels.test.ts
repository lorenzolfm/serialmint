import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import { short } from '#lib/format.ts';
import { OutboxState } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import Admins from '../routes/admins/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import { ME, OTHER, signedIn } from './backend.ts';

const place = vi.hoisted(() => ({ url: new URL('http://localhost/admins') }));
vi.mock('$app/state', () => ({ page: place }));

function stubClipboard() {
	const writeText = vi.fn(() => Promise.resolve());
	vi.stubGlobal('navigator', { clipboard: { writeText } });
	return writeText;
}

function visibleButtonText(button: HTMLElement): string {
	return [...button.childNodes]
		.filter((node) => !(node instanceof HTMLElement && node.classList.contains('hush')))
		.map((node) => node.textContent ?? '')
		.join('')
		.trim();
}

test('admins table exposes unique row-specific copy button names', async () => {
	const writeText = stubClipboard();
	await signedIn(['ListAdmins'], {
		listAdmins: () => ({
			admins: [
				{ publicId: ME, email: 'a***@example.com' },
				{ publicId: OTHER, email: 'b***@example.com' }
			]
		})
	});

	render(Admins);
	await screen.findByText('a***@example.com');

	const names = new Set<string>();
	for (const id of [ME, OTHER]) {
		const label = `admin ID ${short(id)}`;
		const button = screen.getByRole('button', { name: `Copy ${label}` });
		expect(visibleButtonText(button)).toBe('Copy');
		expect(button.textContent?.trim()).toBe(`Copy ${label}`);
		names.add(button.textContent?.trim() ?? '');

		await fireEvent.click(button);
		await waitFor(() =>
			expect(screen.getByRole('button', { name: `Copied ${label}` })).toBe(button)
		);
		expect(writeText).toHaveBeenLastCalledWith(id);
	}
	expect(names.size).toBe(2);
});

test('melts table exposes unique row-specific copy button names', async () => {
	const writeText = stubClipboard();
	const rows = [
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
			outboxState: OutboxState.FINISHED
		}
	];

	await signedIn(['ListPendingMelts'], {
		listPendingMelts: () => ({ melts: rows })
	});

	render(Melts);
	await screen.findByText(/^Melt 42,/);

	const names = new Set<string>();
	for (const melt of rows) {
		const label = `payment hash for melt ${melt.id}`;
		const button = screen.getByRole('button', { name: `Copy ${label}` });
		expect(visibleButtonText(button)).toBe('Copy');
		expect(button.textContent?.trim()).toBe(`Copy ${label}`);
		names.add(button.textContent?.trim() ?? '');

		await fireEvent.click(button);
		await waitFor(() =>
			expect(screen.getByRole('button', { name: `Copied ${label}` })).toBe(button)
		);
		expect(writeText).toHaveBeenLastCalledWith(melt.paymentHash);
	}
	expect(names.size).toBe(2);
});
