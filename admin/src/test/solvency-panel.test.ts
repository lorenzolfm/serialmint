import { create } from '@bufbuild/protobuf';
import type { MessageInitShape } from '@bufbuild/protobuf';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import SolvencyPanel from '#lib/components/SolvencyPanel.svelte';
import { GetSolvencyResponseSchema } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import Dashboard from '../routes/+page.svelte';
import { signedIn, unavailable } from './backend.ts';
import { press } from './page.ts';

type Report = Exclude<MessageInitShape<typeof GetSolvencyResponseSchema>, { $typeName: string }>;

function report(change: Report = {}) {
	const healthy: Report = {
		totalOutstandingSatoshis: 900_000n,
		paidUnmintedSatoshis: 100_000n,
		totalLiabilitiesSatoshis: 1_000_000n,
		liabilitiesMaxSatoshis: 2_000_000n,
		channelBalance: { case: 'satoshis', value: 1_200_000n },
		payingAccount: { case: 'payingAccountSatoshis', value: 500_000n },
		evaluation: {
			totalReservesSatoshis: 1_500_000n,
			onchainConfirmedSatoshis: 300_000n,
			onchainUnconfirmedSatoshis: 15_000n,
			channelPendingOpenSatoshis: 0n,
			channelUnsettledSatoshis: 35_000n,
			limbo: { channelLimboSatoshis: 75_000n, uncoveredDeficitSatoshis: 0n },
			solvent: true
		}
	};
	return create(GetSolvencyResponseSchema, { ...healthy, ...change });
}

test('healthy verdict uses status role, omits links, and collapses breakdown', async () => {
	await signedIn(['GetSolvency', 'GetControls', 'ListPendingMelts', 'ListCrons']);
	const { container } = render(SolvencyPanel, { report: report() });

	expect(screen.getByRole('status').textContent).toContain('Solvent');
	expect(screen.queryByRole('alert')).toBeNull();
	expect(screen.queryByRole('link', { name: 'Check controls' })).toBeNull();
	expect(screen.queryByRole('link', { name: 'See pending melts' })).toBeNull();
	expect(screen.queryByRole('link', { name: 'See crons' })).toBeNull();

	const details = container.querySelector('details');
	expect(details?.open).toBe(false);
	expect(screen.getByText('No keysets have issued ecash yet.')).toBeTruthy();
});

test('insolvent verdict uses alert role, auto-opens grouped tables, and gates links', async () => {
	await signedIn(['GetSolvency', 'GetControls', 'ListCrons']);
	const { container } = render(SolvencyPanel, {
		report: report({
			totalLiabilitiesSatoshis: 2_000_000n,
			liabilitiesMaxSatoshis: 2_000_000n,
			payingAccount: { case: 'payingAccountUnavailable', value: {} },
			evaluation: {
				totalReservesSatoshis: 1_880_000n,
				onchainConfirmedSatoshis: 460_000n,
				onchainUnconfirmedSatoshis: 15_000n,
				limbo: { channelLimboSatoshis: 75_000n, uncoveredDeficitSatoshis: 45_000n },
				deficitSatoshis: 120_000n,
				solvent: false
			}
		})
	});

	const alert = screen.getByRole('alert');
	expect(alert.textContent).toContain('Insolvent');
	expect(within(alert).getByRole('link', { name: 'Check controls' }).getAttribute('href')).toBe(
		'/controls'
	);
	expect(within(alert).queryByRole('link', { name: 'See pending melts' })).toBeNull();
	expect(within(alert).getByRole('link', { name: 'See crons' }).getAttribute('href')).toBe(
		'/crons'
	);

	const details = container.querySelector('details');
	expect(details?.open).toBe(true);
	expect(screen.getByRole('heading', { name: 'Reserves' })).toBeTruthy();
	expect(screen.getByRole('heading', { name: 'Excluded from reserves' })).toBeTruthy();
	expect(screen.getByRole('heading', { name: 'Liabilities' })).toBeTruthy();
	expect(screen.getByRole('heading', { name: 'Ecash by keyset' })).toBeTruthy();

	const litdTile = screen.getByText('litd account').closest('.stat');
	expect(litdTile?.querySelector('dd.bad')?.textContent).toContain('Unknown');

	const meterFill = screen.getByRole('meter').querySelector('div');
	expect(meterFill?.classList.contains('bad')).toBe(true);
});

test('cap meter uses warn class at 90% and default below 90%', async () => {
	await signedIn(['GetSolvency']);
	const { rerender } = render(SolvencyPanel, {
		report: report({ totalLiabilitiesSatoshis: 1_800_000n, liabilitiesMaxSatoshis: 2_000_000n })
	});

	const fill = screen.getByRole('meter').querySelector('div');
	expect(fill?.classList.contains('warn')).toBe(true);
	expect(fill?.classList.contains('bad')).toBe(false);

	await rerender({
		report: report({ totalLiabilitiesSatoshis: 1_000_000n, liabilitiesMaxSatoshis: 2_000_000n })
	});
	expect(fill?.classList.contains('warn')).toBe(false);
	expect(fill?.classList.contains('bad')).toBe(false);
});

test('Assets tile distinguishes ChannelOnly from Unavailable', async () => {
	await signedIn(['GetSolvency']);
	const { rerender } = render(SolvencyPanel, {
		report: report({
			evaluation: undefined,
			totalLiabilitiesSatoshis: undefined,
			channelBalance: { case: 'satoshis', value: 420_000n }
		})
	});

	const tile = () => screen.getByText('Assets').closest('.stat');
	expect(tile()?.textContent).toContain('420,000 sat');
	expect(tile()?.textContent).toContain('Channels only');
	expect(tile()?.querySelector('dd.bad')).toBeNull();

	await rerender({
		report: report({
			evaluation: undefined,
			totalLiabilitiesSatoshis: undefined,
			channelBalance: { case: 'unavailable', value: {} }
		})
	});
	expect(tile()?.querySelector('dd.bad')?.textContent).toContain('Unknown');
});

test('an overspent keyset has one row, which shows the excess', async () => {
	await signedIn(['GetSolvency']);
	render(SolvencyPanel, {
		report: report({
			keysets: [
				{ keysetId: '00aa', issuedSatoshis: 10n, spentSatoshis: 15n, outstandingSatoshis: 0n },
				{ keysetId: '00bb', issuedSatoshis: 10n, spentSatoshis: 4n, outstandingSatoshis: 6n }
			],
			ledgerAnomalies: [
				{ keysetId: '00aa', issuedSatoshis: 10n, spentSatoshis: 15n, excessSpentSatoshis: 5n }
			]
		})
	});

	const table = within(screen.getByRole('table', { name: 'Ecash by keyset' }));
	expect(table.getAllByText('00aa')).toHaveLength(1);
	expect(table.getAllByText('00bb')).toHaveLength(1);
	const overspent = table.getByText('00aa').closest('tr');
	expect(overspent?.textContent).toContain('Overspent');
	expect(overspent?.querySelector('td:last-child')?.textContent).toBe('−5 sat');
});

test('manual disclosure toggle persists on refresh and opens on new incident', async () => {
	await signedIn(['GetSolvency']);
	const bad = report({
		evaluation: { totalReservesSatoshis: 500_000n, deficitSatoshis: 500_000n, solvent: false }
	});
	const { container, rerender } = render(SolvencyPanel, { report: bad });
	const details = container.querySelector('details') as HTMLDetailsElement;
	expect(details.open).toBe(true);

	details.open = false;
	await fireEvent(details, new Event('toggle'));
	expect(details.open).toBe(false);

	await rerender({
		report: report({
			evaluation: { totalReservesSatoshis: 400_000n, deficitSatoshis: 600_000n, solvent: false }
		})
	});
	expect(details.open).toBe(false);

	await rerender({ report: report() });
	expect(details.open).toBe(false);

	await rerender({ report: bad });
	expect(details.open).toBe(true);
});

test('dashboard header shows UTC snapshot timestamp and Refreshing state', async () => {
	vi.useFakeTimers({ toFake: ['Date'] });
	vi.setSystemTime(new Date('2026-12-25T09:45:12Z'));
	try {
		const resolvers: Array<(value: ReturnType<typeof report>) => void> = [];
		await signedIn(['GetSolvency'], {
			getSolvency: () =>
				new Promise<ReturnType<typeof report>>((resolve) => {
					resolvers.push(resolve);
				})
		});
		render(Dashboard);

		const loadingButton = screen.getByRole('button', { name: 'Refreshing…' }) as HTMLButtonElement;
		expect(loadingButton.disabled).toBe(false);
		expect(loadingButton.getAttribute('aria-disabled')).toBe('true');
		expect(loadingButton.getAttribute('aria-busy')).toBe('true');
		expect(screen.queryByText(/Updated /)).toBeNull();

		await waitFor(() => expect(resolvers).toHaveLength(1));
		resolvers[0]?.(report());
		await waitFor(() => {
			const readyButton = screen.getByRole('button', { name: 'Refresh' }) as HTMLButtonElement;
			expect(readyButton.disabled).toBe(false);
			expect(readyButton.getAttribute('aria-disabled')).toBeNull();
		});
		expect(screen.getByText('Updated 2026-12-25 09:45:12 UTC')).toBeTruthy();

		vi.setSystemTime(new Date('2026-12-25T09:50:00Z'));
		await fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
		const refreshingButton = screen.getByRole('button', {
			name: 'Refreshing…'
		}) as HTMLButtonElement;
		expect(refreshingButton.disabled).toBe(false);
		expect(refreshingButton.getAttribute('aria-disabled')).toBe('true');

		await waitFor(() => expect(resolvers).toHaveLength(2));
		resolvers[1]?.(report());
		await waitFor(() => {
			expect(screen.getByText('Updated 2026-12-25 09:50:00 UTC')).toBeTruthy();
		});
	} finally {
		vi.useRealTimers();
	}
});

test('dashboard header keeps the time of the oldest figures on screen', async () => {
	vi.useFakeTimers({ toFake: ['Date'] });
	vi.setSystemTime(new Date('2026-12-25T09:45:12Z'));
	try {
		let down = false;
		await signedIn(['GetSolvency', 'GetActivity'], {
			getSolvency: () => (down ? unavailable() : report()),
			getActivity: () => ({})
		});
		render(Dashboard);
		expect(await screen.findByRole('button', { name: 'Refresh' })).toBeTruthy();
		expect(screen.getByText('Updated 2026-12-25 09:45:12 UTC')).toBeTruthy();

		down = true;
		vi.setSystemTime(new Date('2026-12-25T09:50:00Z'));
		await press('Refresh');
		expect(await screen.findByText(/Could not load solvency/)).toBeTruthy();
		expect(await screen.findByRole('button', { name: 'Refresh' })).toBeTruthy();
		expect(screen.getByText('Updated 2026-12-25 09:45:12 UTC')).toBeTruthy();

		down = false;
		await press('Refresh');
		expect(await screen.findByText('Updated 2026-12-25 09:50:00 UTC')).toBeTruthy();
	} finally {
		vi.useRealTimers();
	}
});
