import { readFileSync } from 'node:fs';
import { createRawSnippet } from 'svelte';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import Field from '#lib/components/Field.svelte';
import PermissionsPanel from '#lib/components/PermissionsPanel.svelte';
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
import Messages from '../routes/messages/+page.svelte';
import { ME, OTHER, at, passkey, signedIn } from './backend.ts';
import { choose, dialog, press, submit, type } from './page.ts';

const place = vi.hoisted(() => ({ url: new URL('http://localhost/admins') }));
vi.mock('$app/state', () => ({ page: place }));

type NonEmpty<T> = readonly [T, ...T[]];
type RowHeaderName = string | RegExp;

function expectColumnHeaders(table: HTMLElement, names: NonEmpty<string>) {
	const headers = within(table).getAllByRole('columnheader');
	expect(headers.map((header) => header.textContent?.trim())).toEqual(names);
	for (const header of headers) {
		expect(header.getAttribute('scope')).toBe('col');
	}
}

function assertRowHeaders(table: HTMLElement, names: NonEmpty<RowHeaderName>) {
	const rows = Array.from(table.querySelectorAll('tbody > tr'));
	const headers = within(table).getAllByRole('rowheader');
	expect(rows).toHaveLength(names.length);
	expect(headers).toHaveLength(names.length);
	for (const [index, expected] of names.entries()) {
		const header = headers[index];
		const row = rows[index];
		if (header === undefined || row === undefined) {
			throw new Error(`missing row header at index ${index}`);
		}
		expect(row.firstElementChild).toBe(header);
		const text = header.textContent?.trim() ?? '';
		if (expected instanceof RegExp) {
			expect(text).toMatch(expected);
		} else {
			expect(text).toBe(expected);
		}
		expect(header.getAttribute('scope')).toBe('row');
	}
}

function expectRowHeaders(table: HTMLElement, names: NonEmpty<RowHeaderName>) {
	assertRowHeaders(table, names);
	expect(within(table).queryAllByRole('columnheader')).toHaveLength(0);
}

function expectTableHeaders(
	table: HTMLElement,
	columns: NonEmpty<string>,
	rows: NonEmpty<RowHeaderName>
) {
	expectColumnHeaders(table, columns);
	assertRowHeaders(table, rows);
}

function expectScrollRegion(name: string, tag: 'DIV' | 'PRE' | 'CODE' = 'DIV'): HTMLElement {
	const region = screen.getByRole('region', { name });
	expect(region.tagName).toBe(tag);
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');
	return region;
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

	const reservesRegion = expectScrollRegion('Reserves');
	expectRowHeaders(within(reservesRegion).getByRole('table', { name: 'Reserves' }), [
		'In channels',
		'On-chain, confirmed'
	]);
	const excludedRegion = expectScrollRegion('Excluded from reserves');
	expectRowHeaders(within(excludedRegion).getByRole('table', { name: 'Excluded from reserves' }), [
		'On-chain, unconfirmed',
		'Channels closing',
		'Channels opening',
		'Payments in flight'
	]);
	const liabilitiesRegion = expectScrollRegion('Liabilities');
	expectRowHeaders(within(liabilitiesRegion).getByRole('table', { name: 'Liabilities' }), [
		'Ecash out',
		'Paid, not claimed yet'
	]);

	const keysetsRegion = expectScrollRegion('Ecash by keyset');
	const keysetsTable = within(keysetsRegion).getByRole('table', { name: 'Ecash by keyset' });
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

test('melts table sets header scopes and labels each row action with its melt ID', async () => {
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

	const meltsRegion = expectScrollRegion('Pending melts table');
	expectTableHeaders(
		within(meltsRegion).getByRole('table'),
		['Payment hash', 'Amount', 'Fee reserve', 'Pending since', 'State', 'Actions'],
		[
			new RegExp(`^${short('a'.repeat(64))}[\\s\\S]*Melt 42, message 101$`),
			new RegExp(`^${short('b'.repeat(64))}[\\s\\S]*Melt 43, message 102$`)
		]
	);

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
	const adminsRegion = expectScrollRegion('Admins table');
	expect(adminsRegion.contains(adminsTable)).toBe(true);
	const sectionRegion = screen.getByRole('region', { name: `Permissions of ${short(OTHER)}` });
	const permissionsRegion = expectScrollRegion('Live permissions');
	expect(sectionRegion.contains(permissionsRegion)).toBe(true);
	expect(permissionsRegion.contains(permissionsTable)).toBe(true);
	expectColumnHeaders(adminsTable, ['Admin', 'Email', 'Status', 'Created', 'Actions']);
	expectColumnHeaders(permissionsTable, ['Permission', 'Granted', 'Ends', 'Actions']);

	for (const id of [ME, OTHER]) {
		const button = screen.getByRole('button', { name: `Permissions for ${short(id)}` });
		expect(button.textContent?.trim()).toBe('Permissions');
		expect(button.getAttribute('aria-pressed')).toBe(id === OTHER ? 'true' : 'false');
	}
});

test('read-only permissions table stays keyboard-focusable without Actions buttons', async () => {
	await signedIn(['ListPermissions', 'RevokePermission'], {
		listPermissions: () => ({
			permissions: [{ method: methodPath('GetControls') }]
		})
	});

	render(PermissionsPanel, { publicId: ME });
	await screen.findByText('GetControls');

	const sectionRegion = screen.getByRole('region', { name: `Permissions of ${short(ME)}` });
	const region = expectScrollRegion('Live permissions');
	expect(sectionRegion.contains(region)).toBe(true);
	expectColumnHeaders(within(region).getByRole('table'), ['Permission', 'Granted', 'Ends']);
	expect(within(region).queryAllByRole('button')).toHaveLength(0);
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

	const limitsRegion = expectScrollRegion('Limits');
	expect(limitsRegion.getAttribute('aria-labelledby')).toBe('limits');
	const limitsTable = within(limitsRegion).getByRole('table');
	expectTableHeaders(
		limitsTable,
		['Limit', 'Value', 'Variable'],
		[
			'Most ecash the mint may owe',
			'Smallest mint',
			'Largest mint',
			'Smallest melt',
			'Largest melt',
			'Life of a mint quote',
			'Life of a melt quote'
		]
	);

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

test('keysets, crons, and logs tables set header scopes', async () => {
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
	const keysetsRegion = expectScrollRegion('Keysets table');
	expectTableHeaders(
		within(keysetsRegion).getByRole('table'),
		['Keyset', 'Status', 'Unit', 'Index', 'Input fee', 'Created', 'Deactivated'],
		[/^00active\b/]
	);
	keysets.unmount();

	const crons = render(Crons);
	await screen.findByText('check-solvency');
	expectTableHeaders(
		within(crons.container).getByRole('table'),
		['Cron', 'Every', 'Last run', 'Switch', 'Actions'],
		[/^check-solvency\b/]
	);
	crons.unmount();

	const logs = render(Logs);
	await screen.findByText('OK');
	const logsRegion = expectScrollRegion('Admin logs table');
	expectColumnHeaders(within(logsRegion).getByRole('table'), [
		'Time',
		'Admin',
		'Method',
		'Result',
		'Request'
	]);
	logs.unmount();
});

test('MCP tokens table sets column scopes and labels each Revoke button', async () => {
	passkey();
	const tokenValue = `serialmint_mcp_${'9'.repeat(32)}`;
	await signedIn(['ListMcpTokens', 'RevokeMcpToken', 'CreateMcpToken'], {
		listMcpTokens: () => ({
			tokens: ['laptop', 'server'].map((name) => ({
				publicId: `id of ${name}`,
				name,
				createdBy: ME,
				state: { case: 'active' as const, value: {} }
			}))
		}),
		createMcpToken: () => ({ publicId: 'id-new', token: tokenValue })
	});

	render(McpTokens);
	await screen.findByText('laptop');

	const tokensRegion = expectScrollRegion('MCP tokens table');
	expectColumnHeaders(within(tokensRegion).getByRole('table'), [
		'Token',
		'Made',
		'Ends',
		'Status',
		'Actions'
	]);
	for (const name of ['laptop', 'server']) {
		const revoke = screen.getByRole('button', { name: `Revoke ${name}` });
		expect(revoke.textContent?.trim()).toBe('Revoke');
	}

	await press('Create a token');
	await type('Name', 'ops-agent', dialog());
	await submit(dialog());
	await screen.findByText(tokenValue);

	expectScrollRegion('MCP endpoint', 'CODE');
	expectScrollRegion('MCP authorization header', 'CODE');
	expectScrollRegion('MCP client config', 'PRE');
});

test('MCP calls table sets column scopes', async () => {
	const encoder = new TextEncoder();
	await signedIn(['ListMcpCalls'], {
		listMcpCalls: () => ({
			calls: [
				{
					id: 1n,
					tokenPublicId: '01955555-5555-7555-8555-555555555555',
					tokenName: 'ops',
					adminPublicId: ME,
					tool: 'get_solvency',
					arguments: encoder.encode('{"limit":10}'),
					outcome: { kind: { case: 'answered', value: {} } }
				}
			]
		})
	});

	render(McpCalls);
	await screen.findByRole('table');
	const callsRegion = expectScrollRegion('MCP calls table');
	expectColumnHeaders(within(callsRegion).getByRole('table'), [
		'Time',
		'Token',
		'Tool',
		'Outcome',
		'Arguments'
	]);
	await fireEvent.click(screen.getByText('Show arguments'));
	const argsRegion = expectScrollRegion('Arguments for call 1', 'PRE');
	expect(argsRegion.textContent).toContain('"limit": 10');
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

test('dead message payloads render as focusable preformatted scroll regions', async () => {
	await signedIn(['ListDeadMessages'], {
		listDeadMessages: () => ({
			messages: [
				{
					id: 7n,
					address: 'melt.pay',
					lastError: 'timeout',
					payload: '{"quote_id":"q-7","token":"secret"}'
				},
				{
					id: 8n,
					address: 'melt.check',
					lastError: 'unavailable',
					payload: '{"quote_id":"q-8"}'
				}
			]
		})
	});

	render(Messages);
	await screen.findByText('melt.pay');

	const first = expectScrollRegion('Message 7 contents', 'PRE');
	expect(first.textContent).toBe('{\n  "quote_id": "q-7",\n  "token": "[redacted]"\n}');
	const second = expectScrollRegion('Message 8 contents', 'PRE');
	expect(second.textContent).toBe('{\n  "quote_id": "q-8"\n}');
});

function styleBlock(svelteSource: string, label: string): string {
	const style = svelteSource.match(/<style[^>]*>([\s\S]*?)<\/style>/)?.[1];
	expect(style, `${label} <style> block`).toBeDefined();
	return style ?? '';
}

function cssLength(token: string): number {
	if (token === '0') return 0;
	const match = token.match(/^(\d+(?:\.\d+)?|\.\d+)(?:px|rem|em)$/);
	expect(match, `expected CSS length token, got "${token}"`).not.toBeNull();
	return Number(match?.[1]);
}

function expectPositiveVerticalPadding(ruleBody: string, label: string) {
	let top: number | null = null;
	let bottom: number | null = null;
	for (const declaration of ruleBody.split(';')) {
		const colon = declaration.indexOf(':');
		if (colon === -1) continue;
		const property = declaration.slice(0, colon).trim();
		const value = declaration.slice(colon + 1).trim();
		if (property === 'padding') {
			const parts = value.split(/\s+/).filter(Boolean);
			expect(parts.length, `${label} padding parts`).toBeGreaterThanOrEqual(1);
			expect(parts.length, `${label} padding parts`).toBeLessThanOrEqual(4);
			const first = parts[0];
			if (first === undefined) continue;
			top = cssLength(first);
			bottom = parts.length >= 3 && parts[2] !== undefined ? cssLength(parts[2]) : top;
		} else if (property === 'padding-top') {
			top = cssLength(value);
		} else if (property === 'padding-bottom') {
			bottom = cssLength(value);
		} else if (property === 'padding-block') {
			const parts = value.split(/\s+/).filter(Boolean);
			expect(parts.length, `${label} padding-block parts`).toBeGreaterThanOrEqual(1);
			expect(parts.length, `${label} padding-block parts`).toBeLessThanOrEqual(2);
			const first = parts[0];
			if (first === undefined) continue;
			top = cssLength(first);
			bottom = parts[1] !== undefined ? cssLength(parts[1]) : top;
		} else if (property === 'padding-block-start') {
			top = cssLength(value);
		} else if (property === 'padding-block-end') {
			bottom = cssLength(value);
		}
	}
	expect(top, `${label} top padding`).not.toBeNull();
	expect(bottom, `${label} bottom padding`).not.toBeNull();
	expect(top, `${label} top padding`).toBeGreaterThan(0);
	expect(bottom, `${label} bottom padding`).toBeGreaterThan(0);
}

test('global button styles allow label wrapping with bounded width and vertical padding', () => {
	const read = (path: string) => readFileSync(new URL(path, import.meta.url), 'utf8');
	const appCss = read('../app.css');
	const confirmDialogStyle = styleBlock(
		read('../lib/components/ConfirmDialog.svelte'),
		'ConfirmDialog'
	);
	const identifierStyle = styleBlock(read('../lib/components/Identifier.svelte'), 'Identifier');
	const adminsStyle = styleBlock(read('../routes/admins/+page.svelte'), 'Admins');

	const buttonRule = appCss.match(/button,\s*\.button\s*\{([^}]*)\}/)?.[1] ?? '';
	expect(buttonRule).not.toBe('');
	expect(buttonRule).not.toMatch(/white-space:\s*nowrap/);
	expect(buttonRule).toMatch(/white-space:\s*normal;/);
	expect(buttonRule).toMatch(/max-width:\s*100%;/);
	expect(buttonRule).toMatch(/text-align:\s*center;/);
	expect(buttonRule).toMatch(/overflow-wrap:\s*break-word;/);
	expectPositiveVerticalPadding(buttonRule, 'button, .button');

	const compactRule = appCss.match(/button\.compact,\s*\.button\.compact\s*\{([^}]*)\}/)?.[1] ?? '';
	expect(compactRule).not.toBe('');
	expectPositiveVerticalPadding(compactRule, 'button.compact, .button.compact');
	expect(adminsStyle).not.toMatch(/\.button\.compact\s*\{/);

	const identifierButtonRule = identifierStyle.match(/(?:^|\n)\s*button\s*\{([^}]*)\}/)?.[1] ?? '';
	expect(identifierButtonRule).not.toBe('');
	expectPositiveVerticalPadding(identifierButtonRule, 'Identifier button');

	const quietRule = confirmDialogStyle.match(/\.quiet\s*\{([^}]*)\}/)?.[1] ?? '';
	expect(quietRule).not.toBe('');
	expect(quietRule).toMatch(/text-align:\s*left;/);
	expect(quietRule).not.toMatch(/padding(?:-(?:top|bottom|block(?:-start|-end)?))?\s*:/);
});

test('MCP calls links inverted UTC range inputs to alert and clears when valid', async () => {
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(1));

	const form = screen.getByRole('form', { name: 'Search MCP calls' });
	const fromInput = within(form).getByLabelText('From (UTC)');
	const toInput = within(form).getByLabelText('To (UTC)');
	expect(fromInput.getAttribute('aria-invalid')).toBeNull();
	expect(fromInput.getAttribute('aria-describedby')).toBeNull();
	expect(toInput.getAttribute('aria-invalid')).toBeNull();
	expect(toInput.getAttribute('aria-describedby')).toBeNull();

	await type('From (UTC)', '2026-12-27T03:00', form);
	await type('To (UTC)', '2026-12-27T02:00', form);
	await submit(form.parentElement ?? document.body);

	const alert = screen.getByRole('alert');
	expect(alert.textContent?.trim()).toBe('From (UTC) must be at or before To (UTC).');
	expect(alert.id).toBeTruthy();
	expect(fromInput.getAttribute('aria-invalid')).toBe('true');
	expect(fromInput.getAttribute('aria-describedby')).toBe(alert.id);
	expect(toInput.getAttribute('aria-invalid')).toBe('true');
	expect(toInput.getAttribute('aria-describedby')).toBe(alert.id);

	await type('To (UTC)', '2026-12-27T04:00', form);
	expect(screen.queryByRole('alert')).toBeNull();
	expect(fromInput.getAttribute('aria-invalid')).toBeNull();
	expect(fromInput.getAttribute('aria-describedby')).toBeNull();
	expect(toInput.getAttribute('aria-invalid')).toBeNull();
	expect(toInput.getAttribute('aria-describedby')).toBeNull();

	await type('To (UTC)', '2026-12-27T02:00', form);
	expect(screen.queryByRole('alert')).toBeNull();
	expect(fromInput.getAttribute('aria-invalid')).toBeNull();
	expect(toInput.getAttribute('aria-invalid')).toBeNull();
	await submit(form.parentElement ?? document.body);
	expect(fromInput.getAttribute('aria-invalid')).toBe('true');
	await press('Clear', form);
	expect(screen.queryByRole('alert')).toBeNull();
	expect(fromInput.getAttribute('aria-invalid')).toBeNull();
	expect(fromInput.getAttribute('aria-describedby')).toBeNull();
	expect(toInput.getAttribute('aria-invalid')).toBeNull();
	expect(toInput.getAttribute('aria-describedby')).toBeNull();
});

test('Admin logs links inverted UTC range inputs to alert and clears when valid', async () => {
	place.url = new URL('http://localhost/logs');
	const listAdminLogs = vi.fn(() => ({ logs: [] }));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await waitFor(() => expect(listAdminLogs).toHaveBeenCalledTimes(1));

	const form = screen.getByRole('form', { name: 'Search the logs' });
	const fromInput = within(form).getByLabelText('From (UTC)');
	const toInput = within(form).getByLabelText('To (UTC)');
	expect(fromInput.getAttribute('aria-invalid')).toBeNull();
	expect(fromInput.getAttribute('aria-describedby')).toBeNull();
	expect(toInput.getAttribute('aria-invalid')).toBeNull();
	expect(toInput.getAttribute('aria-describedby')).toBeNull();

	await type('From (UTC)', '2026-12-24T12:00', form);
	await type('To (UTC)', '2026-12-24T10:00', form);
	await submit(form.parentElement ?? document.body);

	const alert = screen.getByRole('alert');
	expect(alert.textContent?.trim()).toBe('From (UTC) must be at or before To (UTC).');
	expect(alert.id).toBeTruthy();
	expect(fromInput.getAttribute('aria-invalid')).toBe('true');
	expect(fromInput.getAttribute('aria-describedby')).toBe(alert.id);
	expect(toInput.getAttribute('aria-invalid')).toBe('true');
	expect(toInput.getAttribute('aria-describedby')).toBe(alert.id);

	await type('To (UTC)', '2026-12-24T13:00', form);
	expect(screen.queryByRole('alert')).toBeNull();
	expect(fromInput.getAttribute('aria-invalid')).toBeNull();
	expect(fromInput.getAttribute('aria-describedby')).toBeNull();
	expect(toInput.getAttribute('aria-invalid')).toBeNull();
	expect(toInput.getAttribute('aria-describedby')).toBeNull();

	await type('To (UTC)', '2026-12-24T10:00', form);
	expect(screen.queryByRole('alert')).toBeNull();
	expect(fromInput.getAttribute('aria-invalid')).toBeNull();
	expect(toInput.getAttribute('aria-invalid')).toBeNull();
	await submit(form.parentElement ?? document.body);
	expect(fromInput.getAttribute('aria-invalid')).toBe('true');
	await press('Clear', form);
	expect(screen.queryByRole('alert')).toBeNull();
	expect(fromInput.getAttribute('aria-invalid')).toBeNull();
	expect(fromInput.getAttribute('aria-describedby')).toBeNull();
	expect(toInput.getAttribute('aria-invalid')).toBeNull();
	expect(toInput.getAttribute('aria-describedby')).toBeNull();
});

test('Field merges deduplicated errorDescribedBy with error and hint and rejects blank ids', () => {
	const inputSnippet = createRawSnippet<
		[{ id: string; 'aria-invalid': 'true' | undefined; 'aria-describedby': string | undefined }]
	>((control) => ({
		render: () => {
			const c = control();
			const invalid = c['aria-invalid'] === undefined ? '' : ` aria-invalid="${c['aria-invalid']}"`;
			const described =
				c['aria-describedby'] === undefined ? '' : ` aria-describedby="${c['aria-describedby']}"`;
			return `<input id="${c.id}"${invalid}${described} />`;
		}
	}));

	render(Field, {
		label: 'Range bound',
		error: 'Local error',
		hint: 'Helpful hint',
		errorDescribedBy: 'range-alert range-alert',
		children: inputSnippet
	});
	const input = screen.getByLabelText('Range bound');
	expect(input.getAttribute('aria-invalid')).toBe('true');
	const ids = (input.getAttribute('aria-describedby') ?? '').split(' ');
	expect(ids).toEqual([`${input.id}-error`, 'range-alert', `${input.id}-hint`]);

	expect(() =>
		render(Field, {
			label: 'Broken field',
			errorDescribedBy: '   ',
			children: inputSnippet
		})
	).toThrow(/errorDescribedBy/);
});

test('Admin logs links disabled checkbox and Load more button to conditional notes', async () => {
	place.url = new URL('http://localhost/logs');
	const listAdminLogs = vi.fn(() => ({
		logs: [{ id: 10n, method: methodPath('SetControls'), responseCode: 0 }],
		nextBefore: 10n
	}));
	await signedIn(['ListAdminLogs'], { listAdminLogs });
	render(Logs);
	await screen.findByText('OK');

	const checkbox = screen.getByLabelText<HTMLInputElement>('Only changes, not reads');
	expect(checkbox.disabled).toBe(false);
	expect(checkbox.getAttribute('aria-describedby')).toBeNull();

	const loadMoreBefore = screen.getByRole<HTMLButtonElement>('button', { name: 'Load more' });
	expect(loadMoreBefore.disabled).toBe(false);
	expect(loadMoreBefore.getAttribute('aria-describedby')).toBeNull();

	await choose('Method', 'GetSolvency');

	expect(checkbox.disabled).toBe(true);
	const readOnlyNoteId = checkbox.getAttribute('aria-describedby');
	expect(readOnlyNoteId).toBeTruthy();
	const readOnlyNote = readOnlyNoteId === null ? null : document.getElementById(readOnlyNoteId);
	expect(readOnlyNote?.textContent?.trim()).toBe(
		'Includes reads because this method is read-only.'
	);

	const loadMoreDisabled = screen.getByRole<HTMLButtonElement>('button', { name: 'Load more' });
	expect(loadMoreDisabled.disabled).toBe(true);
	const loadMoreNoteId = loadMoreDisabled.getAttribute('aria-describedby');
	expect(loadMoreNoteId).toBeTruthy();
	const loadMoreNote = loadMoreNoteId === null ? null : document.getElementById(loadMoreNoteId);
	expect(loadMoreNote?.textContent?.trim()).toBe(
		'Apply or discard filter changes to load more rows.'
	);

	await choose('Method', 'SetControls');
	expect(checkbox.disabled).toBe(false);
	expect(checkbox.getAttribute('aria-describedby')).toBeNull();

	await press('Discard', screen.getByRole('status'));
	const loadMoreAfter = screen.getByRole<HTMLButtonElement>('button', { name: 'Load more' });
	expect(loadMoreAfter.disabled).toBe(false);
	expect(loadMoreAfter.getAttribute('aria-describedby')).toBeNull();
});
