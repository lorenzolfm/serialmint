import { create } from '@bufbuild/protobuf';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import SolvencyPanel from '#lib/components/SolvencyPanel.svelte';
import { short } from '#lib/format.ts';
import { GetSolvencyResponseSchema, OutboxState } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import Admins from '../routes/admins/+page.svelte';
import Keysets from '../routes/keysets/+page.svelte';
import Logs from '../routes/logs/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import { at, ME, OTHER, signedIn } from './backend.ts';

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

test('keysets table exposes unique row-specific copy button names', async () => {
	const writeText = stubClipboard();
	const ids = ['009a1f293253e41e', '00deadbeef1234567890abcdef'] as const;
	await signedIn(['ListKeysets'], {
		listKeysets: () => ({
			keysets: [
				{
					keysetId: ids[0],
					unit: { case: 'sat', value: {} },
					derivationIndex: 0,
					inputFeePartsPerThousand: 0,
					status: { case: 'active', value: {} }
				},
				{
					keysetId: ids[1],
					unit: { case: 'sat', value: {} },
					derivationIndex: 1,
					inputFeePartsPerThousand: 100,
					status: { case: 'deactivatedAt', value: {} }
				}
			]
		})
	});

	render(Keysets);
	await screen.findByText(short(ids[0]));

	const names = new Set<string>();
	for (const id of ids) {
		const label = `keyset ID ${short(id)}`;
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

test('solvency panel exposes unique row-specific copy button names', async () => {
	const writeText = stubClipboard();
	const balancedIds = ['009a1f293253e41e', '00bbccdd11223344'] as const;
	const overspentId = '00deadbeef1234567890abcdef';
	await signedIn(['GetSolvency']);

	render(SolvencyPanel, {
		report: create(GetSolvencyResponseSchema, {
			totalOutstandingSatoshis: 100n,
			paidUnmintedSatoshis: 0n,
			totalLiabilitiesSatoshis: 100n,
			channelBalance: { case: 'satoshis', value: 200n },
			keysets: [
				{
					keysetId: balancedIds[0],
					issuedSatoshis: 80n,
					spentSatoshis: 20n,
					outstandingSatoshis: 60n
				},
				{
					keysetId: balancedIds[1],
					issuedSatoshis: 50n,
					spentSatoshis: 10n,
					outstandingSatoshis: 40n
				},
				{
					keysetId: overspentId,
					issuedSatoshis: 10n,
					spentSatoshis: 15n,
					outstandingSatoshis: 0n
				}
			],
			ledgerAnomalies: [
				{
					keysetId: overspentId,
					issuedSatoshis: 10n,
					spentSatoshis: 15n,
					excessSpentSatoshis: 5n
				}
			]
		})
	});

	const ids = [...balancedIds, overspentId];
	const names = new Set<string>();
	for (const id of ids) {
		const label = `keyset ID ${short(id)}`;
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
	expect(names.size).toBe(3);
});

test('logs table exposes unique row-specific copy button names', async () => {
	const writeText = stubClipboard();
	const rows = [
		{
			id: 17n,
			at: at('2026-12-24T03:42:18Z'),
			session: { adminPublicId: ME },
			method: methodPath('GrantPermission'),
			responseCode: 0
		},
		{
			id: 18n,
			at: at('2026-12-24T03:45:00Z'),
			session: { adminPublicId: ME },
			method: methodPath('RotateKeyset'),
			responseCode: 0
		},
		{
			id: 19n,
			at: at('2026-12-24T03:48:00Z'),
			session: { adminPublicId: OTHER },
			method: methodPath('SetControls'),
			responseCode: 0
		}
	];
	await signedIn(['ListAdminLogs'], {
		listAdminLogs: () => ({ logs: rows })
	});

	render(Logs);
	await screen.findByRole('button', { name: 'Copy admin ID for log 17' });

	const names = new Set<string>();
	for (const row of rows) {
		const label = `admin ID for log ${row.id}`;
		const button = screen.getByRole('button', { name: `Copy ${label}` });
		expect(visibleButtonText(button)).toBe('Copy');
		expect(button.textContent?.trim()).toBe(`Copy ${label}`);
		names.add(button.textContent?.trim() ?? '');

		await fireEvent.click(button);
		await waitFor(() =>
			expect(screen.getByRole('button', { name: `Copied ${label}` })).toBe(button)
		);
		expect(writeText).toHaveBeenLastCalledWith(row.session.adminPublicId);
	}
	expect(names.size).toBe(3);
});
