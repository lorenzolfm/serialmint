import { render, screen, within } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import { short } from '#lib/format.ts';
import { CronRunOutcome, OutboxState } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import Dashboard from '../routes/+page.svelte';
import Account from '../routes/account/+page.svelte';
import Admins from '../routes/admins/+page.svelte';
import Controls from '../routes/controls/+page.svelte';
import Crons from '../routes/crons/+page.svelte';
import Keysets from '../routes/keysets/+page.svelte';
import Logs from '../routes/logs/+page.svelte';
import McpCalls from '../routes/mcp-calls/+page.svelte';
import McpTokens from '../routes/mcp-tokens/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import { ME, OTHER, at, signedIn } from './backend.ts';

const place = vi.hoisted(() => ({ url: new URL('http://localhost/admins') }));
vi.mock('$app/state', () => ({ page: place }));

function expectColumnHeaders(table: HTMLElement, names: readonly string[]) {
	const headers = within(table).getAllByRole('columnheader');
	expect(headers.map((header) => header.textContent?.trim())).toEqual(names);
	for (const header of headers) {
		expect(header.getAttribute('scope')).toBe('col');
	}
}

function expectRowHeaders(table: HTMLElement, names: readonly string[]) {
	const headers = within(table).getAllByRole('rowheader');
	expect(headers.map((header) => header.textContent?.trim())).toEqual(names);
	for (const header of headers) {
		expect(header.getAttribute('scope')).toBe('row');
	}
	expect(within(table).queryAllByRole('columnheader')).toHaveLength(0);
}

test('solvency and activity tables expose row and column header scopes', async () => {
	await signedIn(['GetSolvency', 'GetActivity'], {
		getSolvency: () => ({
			channelBalance: { case: 'satoshis', value: 100_000n },
			totalOutstandingSatoshis: 90_000n,
			paidUnmintedSatoshis: 5_000n,
			totalLiabilitiesSatoshis: 95_000n,
			evaluation: {
				totalReservesSatoshis: 150_000n,
				onchainConfirmedSatoshis: 50_000n,
				onchainUnconfirmedSatoshis: 1_000n,
				limbo: { channelLimboSatoshis: 0n },
				channelPendingOpenSatoshis: 0n,
				channelUnsettledSatoshis: 0n,
				solvent: true
			},
			keysets: [
				{
					keysetId: '00active',
					issuedSatoshis: 100_000n,
					spentSatoshis: 10_000n,
					outstandingSatoshis: 90_000n
				}
			]
		}),
		getActivity: () => ({
			days: [{ start: at('2026-12-23T00:00:00Z'), mints: 2n, mintedSatoshis: 800n }]
		})
	});

	render(Dashboard);
	await screen.findByText('Solvent');
	await screen.findByText(/800 sat minted and/);

	expectRowHeaders(screen.getByRole('table', { name: 'Reserves' }), [
		'In channels',
		'On-chain, confirmed'
	]);
	expectRowHeaders(screen.getByRole('table', { name: 'Excluded from reserves' }), [
		'On-chain, unconfirmed',
		'Channels closing',
		'Channels opening',
		'Payments in flight'
	]);
	expectRowHeaders(screen.getByRole('table', { name: 'Liabilities' }), [
		'Ecash out',
		'Paid, not claimed yet'
	]);

	const keysetsTable = screen.getByRole('table', { name: 'Ecash by keyset' });
	expectColumnHeaders(keysetsTable, ['Keyset', 'Issued', 'Spent', 'Out']);

	const tables = screen.getAllByRole('table');
	const activityTable = tables[4];
	if (activityTable === undefined) throw new Error('missing activity table');
	expectColumnHeaders(activityTable, [
		'Day (UTC)',
		'Mints',
		'Minted',
		'Melts',
		'Melted',
		'Routing fees'
	]);
});

test('melts table sets column scopes and labels each row action with its melt ID', async () => {
	await signedIn(['ListPendingMelts', 'ReconcileStuckMelt'], {
		listPendingMelts: () => ({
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
					outboxState: OutboxState.FINISHED
				}
			]
		})
	});

	render(Melts);
	await screen.findByText(/^Melt 42,/);

	expectColumnHeaders(screen.getByRole('table'), [
		'Payment hash',
		'Amount',
		'Fee reserve',
		'Pending since',
		'State',
		'Actions'
	]);

	for (const id of [42, 43]) {
		const settle = screen.getByRole('button', { name: `Settle melt ${id}` });
		const release = screen.getByRole('button', { name: `Release melt ${id}` });
		expect(settle.textContent?.trim()).toBe('Settle');
		expect(release.textContent?.trim()).toBe('Release');
	}
});

test('admins and permissions tables set column scopes and label Permissions buttons', async () => {
	place.url = new URL(`http://localhost/admins?admin=${OTHER}`);
	await signedIn(['ListAdmins', 'ListPermissions', 'RevokePermission'], {
		listAdmins: () => ({
			admins: [
				{ publicId: ME, email: 'a***@example.com' },
				{ publicId: OTHER, email: 'b***@example.com' }
			]
		}),
		listPermissions: () => ({
			permissions: [{ method: methodPath('SetControls') }]
		})
	});

	render(Admins);
	await screen.findByText('a***@example.com');
	await screen.findByText('SetControls');

	const [adminsTable, permissionsTable] = screen.getAllByRole('table');
	if (adminsTable === undefined || permissionsTable === undefined) {
		throw new Error('missing admins or permissions table');
	}
	expectColumnHeaders(adminsTable, ['Admin', 'Email', 'Status', 'Created', 'Actions']);
	expectColumnHeaders(permissionsTable, ['Permission', 'Granted', 'Ends', 'Actions']);

	for (const id of [ME, OTHER]) {
		const button = screen.getByRole('button', { name: `Permissions for ${short(id)}` });
		expect(button.textContent?.trim()).toBe('Permissions');
	}
});

test('controls page labels minting and melting buttons and sets limits table scopes', async () => {
	await signedIn(['GetControls', 'SetControls'], {
		getControls: () => ({
			mintDisabled: false,
			meltDisabled: true,
			limits: {
				liabilitiesMaxSatoshis: 500_000n,
				mintMinSatoshis: 1n,
				mintMaxSatoshis: 100_000n,
				meltMinSatoshis: 1n,
				meltMaxSatoshis: 100_000n
			}
		})
	});

	render(Controls);
	await screen.findByText('500,000 sat');

	expectColumnHeaders(screen.getByRole('table'), ['Limit', 'Value', 'Variable']);

	const mintButton = screen.getByRole('button', { name: 'Turn off minting' });
	const meltButton = screen.getByRole('button', { name: 'Turn on melting' });
	expect(mintButton.textContent?.trim()).toBe('Turn off');
	expect(meltButton.textContent?.trim()).toBe('Turn on');
});

test('controls page swaps minting and melting accessible names when states reverse', async () => {
	await signedIn(['GetControls', 'SetControls'], {
		getControls: () => ({ mintDisabled: true, meltDisabled: false })
	});

	render(Controls);
	const mintButton = await screen.findByRole('button', { name: 'Turn on minting' });
	const meltButton = screen.getByRole('button', { name: 'Turn off melting' });
	expect(mintButton.textContent?.trim()).toBe('Turn on');
	expect(meltButton.textContent?.trim()).toBe('Turn off');
});

test('keysets, crons, and logs tables set column header scopes', async () => {
	await signedIn(['ListKeysets', 'ListCrons', 'SetCronEnabled', 'ListAdminLogs'], {
		listKeysets: () => ({
			keysets: [
				{
					keysetId: '00active',
					unit: { case: 'sat', value: {} },
					derivationIndex: 0,
					inputFeePartsPerThousand: 0,
					status: { case: 'active', value: {} }
				}
			]
		}),
		listCrons: () => ({
			enabledByDefault: true,
			crons: [
				{
					key: 'check-solvency',
					switch: { case: 'neverChanged', value: {} },
					latestRun: { outcome: CronRunOutcome.SUCCESS }
				}
			]
		}),
		listAdminLogs: () => ({
			logs: [{ id: 1n, method: methodPath('SignOut'), responseCode: 0 }]
		})
	});

	const keysets = render(Keysets);
	await screen.findByText('00active');
	expectColumnHeaders(within(keysets.container).getByRole('table'), [
		'Keyset',
		'Status',
		'Unit',
		'Index',
		'Input fee',
		'Created',
		'Deactivated'
	]);
	keysets.unmount();

	const crons = render(Crons);
	await screen.findByText('check-solvency');
	expectColumnHeaders(within(crons.container).getByRole('table'), [
		'Cron',
		'Every',
		'Last run',
		'Switch',
		'Actions'
	]);
	crons.unmount();

	const logs = render(Logs);
	await screen.findByText('OK');
	expectColumnHeaders(within(logs.container).getByRole('table'), [
		'Time',
		'Admin',
		'Method',
		'Result',
		'Request'
	]);
	logs.unmount();
});

test('MCP tokens table sets column scopes and labels each Revoke button', async () => {
	await signedIn(['ListMcpTokens', 'RevokeMcpToken'], {
		listMcpTokens: () => ({
			tokens: ['laptop', 'server'].map((name) => ({
				publicId: `id of ${name}`,
				name,
				createdBy: ME,
				state: { case: 'active' as const, value: {} }
			}))
		})
	});

	render(McpTokens);
	await screen.findByText('laptop');

	expectColumnHeaders(screen.getByRole('table'), ['Token', 'Made', 'Ends', 'Status', 'Actions']);
	for (const name of ['laptop', 'server']) {
		const revoke = screen.getByRole('button', { name: `Revoke ${name}` });
		expect(revoke.textContent?.trim()).toBe('Revoke');
	}
});

test('MCP calls table sets column scopes', async () => {
	await signedIn(['ListMcpCalls'], {
		listMcpCalls: () => ({
			calls: [
				{
					id: 1n,
					tokenPublicId: '01955555-5555-7555-8555-555555555555',
					tokenName: 'ops',
					adminPublicId: ME,
					tool: 'get_solvency',
					arguments: new Uint8Array(),
					outcome: { kind: { case: 'answered', value: {} } }
				}
			]
		})
	});

	render(McpCalls);
	await screen.findByText('get_solvency');
	expectColumnHeaders(screen.getByRole('table'), ['Time', 'Token', 'Tool', 'Outcome', 'Arguments']);
});

test('account page distinguishes authenticator and passkey remove buttons', async () => {
	await signedIn([], {
		whoAmI: () => ({ publicId: ME, permissions: [], totpOn: true }),
		listPasskeys: () => ({
			passkeys: [{ name: 'laptop', credentialId: new Uint8Array([1]) }]
		})
	});

	render(Account);
	const passkeyRemove = await screen.findByRole('button', { name: 'Remove passkey laptop' });
	const totpRemove = screen.getByRole('button', { name: 'Remove authenticator app' });
	expect(passkeyRemove.textContent?.trim()).toBe('Remove');
	expect(totpRemove.textContent?.trim()).toBe('Remove');
});
