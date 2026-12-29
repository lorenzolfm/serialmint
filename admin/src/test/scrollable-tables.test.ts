import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { create } from '@bufbuild/protobuf';
import { createRawSnippet } from 'svelte';
import type { ComponentProps } from 'svelte';
import { fireEvent, render, screen, within } from '@testing-library/svelte';
import { expect, test, vi } from 'vitest';
import { methodPath } from '#lib/api/client.ts';
import ActivityPanel from '#lib/components/ActivityPanel.svelte';
import ScrollRegion from '#lib/components/ScrollRegion.svelte';
import {
	CronRunOutcome,
	GetActivityResponseSchema,
	OutboxState
} from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import Admins from '../routes/admins/+page.svelte';
import Crons from '../routes/crons/+page.svelte';
import Keysets from '../routes/keysets/+page.svelte';
import Logs from '../routes/logs/+page.svelte';
import McpCalls from '../routes/mcp-calls/+page.svelte';
import McpTokens from '../routes/mcp-tokens/+page.svelte';
import Melts from '../routes/melts/+page.svelte';
import { ME, at, passkey, signedIn } from './backend.ts';
import { dialog, press, submit, type } from './page.ts';

const SRC_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const RAW_CLASS_SCROLL = /\bclass\s*=\s*(?:"[^"]*\bscroll\b[^"]*"|'[^']*\bscroll\b[^']*')/;
const DIRECTIVE_CLASS_SCROLL = /\bclass:scroll(?:\b|=)/;
const RAW_OVERFLOW_X = /\boverflow-x\s*:\s*(?:auto|scroll)\b/;

function listSvelteFiles(dir: string): string[] {
	const files: string[] = [];
	for (const entry of readdirSync(dir, { withFileTypes: true })) {
		const full = join(dir, entry.name);
		if (entry.isDirectory()) files.push(...listSvelteFiles(full));
		else if (entry.isFile() && entry.name.endsWith('.svelte')) files.push(full);
	}
	return files;
}

function findScrollViolations(relPath: string, source: string): string[] {
	const normalized = relPath.replaceAll('\\', '/');
	if (normalized === 'lib/components/ScrollRegion.svelte') return [];
	const violations: string[] = [];
	if (RAW_CLASS_SCROLL.test(source) || DIRECTIVE_CLASS_SCROLL.test(source)) {
		violations.push(`${normalized}: raw scroll class markup outside ScrollRegion.svelte`);
	}
	if (normalized.startsWith('routes/') && RAW_OVERFLOW_X.test(source)) {
		violations.push(`${normalized}: raw overflow-x: auto/scroll in route`);
	}
	return violations;
}

test('ScrollRegion trims its accessible name and rejects blank labels', () => {
	const table = createRawSnippet(() => ({
		render: () => '<table><tbody><tr><td>Row</td></tr></tbody></table>'
	}));

	const rendered = render(ScrollRegion, { label: '  Audit table  ', children: table });
	const region = screen.getByRole('region', { name: 'Audit table' });
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');
	expect(within(region).getByRole('table')).toBeTruthy();
	rendered.unmount();

	expect(() => render(ScrollRegion, { label: '', children: table })).toThrow(
		'ScrollRegion requires a non-empty label.'
	);
	expect(() => render(ScrollRegion, { label: '   ', children: table })).toThrow(
		'ScrollRegion requires a non-empty label.'
	);
});

test('ScrollRegion supports labelledBy and preformatted blocks', () => {
	const heading = document.createElement('h2');
	heading.id = 'payload-heading';
	heading.textContent = 'Payload details';
	document.body.append(heading);

	const payload = createRawSnippet(() => ({
		render: () => '<span>{"ok":true}</span>'
	}));

	try {
		const rendered = render(ScrollRegion, {
			as: 'pre',
			labelledBy: '  payload-heading  ',
			children: payload
		});
		const region = screen.getByRole('region', { name: 'Payload details' });
		expect(region.tagName).toBe('PRE');
		expect(region.classList.contains('scroll')).toBe(true);
		expect(region.getAttribute('tabindex')).toBe('0');
		expect(region.getAttribute('aria-labelledby')).toBe('payload-heading');
		expect(region.hasAttribute('aria-label')).toBe(false);
		expect(region.textContent).toBe('{"ok":true}');
		rendered.unmount();

		expect(() => render(ScrollRegion, { labelledBy: '', children: payload })).toThrow(
			'ScrollRegion requires a non-empty labelledBy.'
		);
		expect(() => render(ScrollRegion, { labelledBy: '   ', children: payload })).toThrow(
			'ScrollRegion requires a non-empty labelledBy.'
		);
		expect(() =>
			render(ScrollRegion, {
				label: 'Payload',
				labelledBy: 'payload-heading',
				children: payload
			} as unknown as ComponentProps<typeof ScrollRegion>)
		).toThrow('ScrollRegion accepts either label or labelledBy, not both.');
		expect(() =>
			render(ScrollRegion, {
				children: payload
			} as unknown as ComponentProps<typeof ScrollRegion>)
		).toThrow('ScrollRegion requires a non-empty label or labelledBy.');
		expect(() =>
			render(ScrollRegion, {
				as: 'section',
				label: 'Payload',
				children: payload
			} as unknown as ComponentProps<typeof ScrollRegion>)
		).toThrow('ScrollRegion requires as to be "div", "pre", or "code".');
	} finally {
		heading.remove();
	}
});

test('ScrollRegion supports as="code" and merges optional CSS classes with scroll', () => {
	const snippet = createRawSnippet(() => ({
		render: () => '<span>POST /mcp</span>'
	}));

	const codeRendered = render(ScrollRegion, {
		as: 'code',
		class: 'meta-value',
		label: 'MCP endpoint',
		children: snippet
	});
	const codeRegion = screen.getByRole('region', { name: 'MCP endpoint' });
	expect(codeRegion.tagName).toBe('CODE');
	expect(codeRegion.className).toBe('scroll meta-value');
	expect(codeRegion.getAttribute('tabindex')).toBe('0');
	expect(codeRegion.textContent).toBe('POST /mcp');
	codeRendered.unmount();

	const trimmedRendered = render(ScrollRegion, {
		as: 'pre',
		class: '  setup-code  ',
		label: 'MCP client config',
		children: snippet
	});
	const preRegion = screen.getByRole('region', { name: 'MCP client config' });
	expect(preRegion.tagName).toBe('PRE');
	expect(preRegion.className).toBe('scroll setup-code');
	trimmedRendered.unmount();

	const blankClassRendered = render(ScrollRegion, {
		class: '   ',
		label: 'Blank class',
		children: snippet
	});
	const divRegion = screen.getByRole('region', { name: 'Blank class' });
	expect(divRegion.tagName).toBe('DIV');
	expect(divRegion.className).toBe('scroll');
	blankClassRendered.unmount();
});

test('static guardrail rejects raw scroll class and route overflow-x containers', () => {
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<div class="scroll"><table /></div>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<pre class="setup scroll">x</pre>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<div class:scroll={wide}></div>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<style>.x { overflow-x: auto; }</style>')
	).toHaveLength(1);
	expect(
		findScrollViolations('lib/components/ScrollRegion.svelte', '<div class="scroll"></div>')
	).toHaveLength(0);

	const violations = listSvelteFiles(SRC_ROOT).flatMap((file) =>
		findScrollViolations(relative(SRC_ROOT, file), readFileSync(file, 'utf8'))
	);
	expect(violations).toEqual([]);
});

test('ActivityPanel daily volume table scroll wrapper is a focusable named region', async () => {
	await signedIn(['GetActivity']);
	render(ActivityPanel, {
		activity: create(GetActivityResponseSchema, {
			days: [
				{
					start: at('2026-12-23T00:00:00Z'),
					mints: 2n,
					mintedSatoshis: 800n,
					melts: 1n,
					meltedSatoshis: 300n,
					meltFeesSatoshis: 5n
				}
			]
		})
	});

	const region = screen.getByRole('region', { name: 'Daily volume table' });
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');

	const table = within(region).getByRole('table');
	const headers = within(table).getAllByRole('columnheader');
	expect(headers.map((header) => header.textContent?.trim())).toEqual([
		'Day (UTC)',
		'Mints',
		'Minted',
		'Melts',
		'Melted',
		'Routing fees'
	]);
});

test('ActivityPanel omits the daily volume scroll region when there is no volume', async () => {
	await signedIn(['GetActivity']);
	render(ActivityPanel, {
		activity: create(GetActivityResponseSchema, {
			days: [{ start: at('2026-12-23T00:00:00Z'), mintedSatoshis: 0n, meltedSatoshis: 0n }]
		})
	});

	expect(screen.getByText('Nobody minted or melted in this time.')).toBeTruthy();
	expect(screen.queryByRole('region', { name: 'Daily volume table' })).toBeNull();
});

test('crons table scroll wrapper is focusable without SetCronEnabled', async () => {
	await signedIn(['ListCrons'], {
		listCrons: () => ({
			enabledByDefault: true,
			crons: [
				{
					key: 'check-solvency',
					switch: { case: 'neverChanged', value: {} },
					latestRun: { outcome: CronRunOutcome.SUCCESS }
				}
			]
		})
	});

	render(Crons);
	await screen.findByText('check-solvency');

	const cardRegion = screen.getByRole('region', { name: 'All crons' });
	const tableRegion = screen.getByRole('region', { name: 'Crons table' });
	expect(cardRegion.contains(tableRegion)).toBe(true);
	expect(tableRegion.classList.contains('scroll')).toBe(true);
	expect(tableRegion.getAttribute('tabindex')).toBe('0');

	const table = within(tableRegion).getByRole('table');
	const headers = within(table).getAllByRole('columnheader');
	expect(headers.map((header) => header.textContent?.trim())).toEqual([
		'Cron',
		'Every',
		'Last run',
		'Switch'
	]);
	expect(within(tableRegion).queryAllByRole('button')).toHaveLength(0);
});

test('crons table scroll wrapper stays focusable with SetCronEnabled', async () => {
	await signedIn(['ListCrons', 'SetCronEnabled'], {
		listCrons: () => ({
			enabledByDefault: true,
			crons: [
				{
					key: 'check-solvency',
					switch: { case: 'neverChanged', value: {} },
					latestRun: { outcome: CronRunOutcome.SUCCESS }
				}
			]
		})
	});

	render(Crons);
	await screen.findByText('check-solvency');

	const tableRegion = screen.getByRole('region', { name: 'Crons table' });
	expect(tableRegion.classList.contains('scroll')).toBe(true);
	expect(tableRegion.getAttribute('tabindex')).toBe('0');
	expect(within(tableRegion).getByRole('button', { name: 'Turn off check-solvency' })).toBeTruthy();
});

test('crons page omits the crons table scroll region when there are no crons', async () => {
	await signedIn(['ListCrons'], {
		listCrons: () => ({ crons: [] })
	});

	render(Crons);
	await screen.findByText('The mint has no crons to run.');

	expect(screen.queryByRole('region', { name: 'Crons table' })).toBeNull();
});

test('keysets table renders inside a focusable named ScrollRegion', async () => {
	await signedIn(['ListKeysets'], {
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
		})
	});

	const populated = render(Keysets);
	await screen.findByText('00active');
	const region = screen.getByRole('region', { name: 'Keysets table' });
	expect(region.tagName).toBe('DIV');
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');
	expect(within(region).getByRole('table')).toBeTruthy();
	populated.unmount();

	await signedIn(['ListKeysets'], { listKeysets: () => ({ keysets: [] }) });
	render(Keysets);
	await screen.findByText(/The mint has no keyset yet/);
	expect(screen.queryByRole('region', { name: 'Keysets table' })).toBeNull();
});

test('melts table renders inside a focusable named ScrollRegion', async () => {
	await signedIn(['ListPendingMelts'], {
		listPendingMelts: () => ({
			melts: [
				{
					id: 42n,
					amount: 5000n,
					feeReserve: 50n,
					paymentHash: 'a'.repeat(64),
					payMessageId: 101n,
					outboxState: OutboxState.LIVE
				}
			]
		})
	});

	const populated = render(Melts);
	await screen.findByText(/^Melt 42,/);
	const region = screen.getByRole('region', { name: 'Pending melts table' });
	expect(region.tagName).toBe('DIV');
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');
	expect(within(region).getByRole('table')).toBeTruthy();
	populated.unmount();

	await signedIn(['ListPendingMelts'], { listPendingMelts: () => ({ melts: [] }) });
	render(Melts);
	await screen.findByText(/No melt is pending/);
	expect(screen.queryByRole('region', { name: 'Pending melts table' })).toBeNull();
});

test('logs table renders inside a focusable named ScrollRegion', async () => {
	await signedIn(['ListAdminLogs'], {
		listAdminLogs: () => ({
			logs: [{ id: 1n, method: methodPath('SignOut'), responseCode: 0 }]
		})
	});

	const populated = render(Logs);
	await screen.findByText('OK');
	const region = screen.getByRole('region', { name: 'Admin logs table' });
	expect(region.tagName).toBe('DIV');
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');
	expect(within(region).getByRole('table')).toBeTruthy();
	populated.unmount();

	await signedIn(['ListAdminLogs'], { listAdminLogs: () => ({ logs: [] }) });
	render(Logs);
	await screen.findByText(/No call matches/);
	expect(screen.queryByRole('region', { name: 'Admin logs table' })).toBeNull();
});

test('admins table renders inside a focusable named ScrollRegion', async () => {
	await signedIn(['ListAdmins'], {
		listAdmins: () => ({
			admins: [{ publicId: ME, email: 'a***@example.com' }]
		})
	});

	const populated = render(Admins);
	await screen.findByText('a***@example.com');
	const region = screen.getByRole('region', { name: 'Admins table' });
	expect(region.tagName).toBe('DIV');
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');
	expect(within(region).getByRole('table')).toBeTruthy();
	populated.unmount();

	await signedIn(['ListAdmins'], { listAdmins: () => ({ admins: [] }) });
	render(Admins);
	await screen.findByText('No admin matches.');
	expect(screen.queryByRole('region', { name: 'Admins table' })).toBeNull();
});

test('mcp-tokens table and setup blocks render inside focusable named ScrollRegions', async () => {
	const { get } = passkey();
	const tokenValue = `serialmint_mcp_${'9'.repeat(32)}`;
	await signedIn(['ListMcpTokens', 'CreateMcpToken'], {
		listMcpTokens: () => ({
			tokens: [
				{
					publicId: 'id-laptop',
					name: 'laptop',
					createdBy: ME,
					state: { case: 'active', value: {} }
				}
			]
		}),
		createMcpToken: vi.fn(() => ({ publicId: 'id-new', token: tokenValue }))
	});

	render(McpTokens);
	await screen.findByText('laptop');

	const tableRegion = screen.getByRole('region', { name: 'MCP tokens table' });
	expect(tableRegion.tagName).toBe('DIV');
	expect(tableRegion.classList.contains('scroll')).toBe(true);
	expect(tableRegion.getAttribute('tabindex')).toBe('0');
	expect(within(tableRegion).getByRole('table')).toBeTruthy();

	await press('Create a token');
	await type('Name', 'ci-agent', dialog());
	await submit(dialog());
	await screen.findByText(tokenValue);
	expect(get).toHaveBeenCalledOnce();

	const endpointRegion = screen.getByRole('region', { name: 'MCP endpoint' });
	expect(endpointRegion.tagName).toBe('CODE');
	expect(endpointRegion.classList.contains('scroll')).toBe(true);
	expect(endpointRegion.classList.contains('meta-value')).toBe(true);
	expect(endpointRegion.getAttribute('tabindex')).toBe('0');
	expect(endpointRegion.textContent).toBe('POST /mcp');

	const headerRegion = screen.getByRole('region', { name: 'MCP authorization header' });
	expect(headerRegion.tagName).toBe('CODE');
	expect(headerRegion.classList.contains('scroll')).toBe(true);
	expect(headerRegion.classList.contains('meta-value')).toBe(true);
	expect(headerRegion.getAttribute('tabindex')).toBe('0');
	expect(headerRegion.textContent).toBe('Authorization: Bearer ${SERIALMINT_MCP_TOKEN}');

	const configRegion = screen.getByRole('region', { name: 'MCP client config' });
	expect(configRegion.tagName).toBe('PRE');
	expect(configRegion.classList.contains('scroll')).toBe(true);
	expect(configRegion.classList.contains('setup-code')).toBe(true);
	expect(configRegion.getAttribute('tabindex')).toBe('0');
	expect(configRegion.textContent).toContain('"mcpServers"');
});

test('mcp-calls arguments block renders inside a focusable named ScrollRegion', async () => {
	const encoder = new TextEncoder();
	await signedIn(['ListMcpCalls'], {
		listMcpCalls: () => ({
			calls: [
				{
					id: 7n,
					tokenPublicId: '01955555-5555-7555-8555-555555555555',
					tokenName: 'ops',
					adminPublicId: ME,
					tool: 'get_solvency',
					arguments: encoder.encode('{"limit":20}'),
					outcome: { kind: { case: 'answered', value: {} } }
				}
			]
		})
	});

	render(McpCalls);
	await screen.findByRole('table');

	const tableRegion = screen.getByRole('region', { name: 'MCP calls table' });
	expect(tableRegion.tagName).toBe('DIV');
	expect(tableRegion.classList.contains('scroll')).toBe(true);
	expect(tableRegion.getAttribute('tabindex')).toBe('0');

	await fireEvent.click(screen.getByText('Show arguments'));
	const argsRegion = screen.getByRole('region', { name: 'Arguments for call 7' });
	expect(argsRegion.tagName).toBe('PRE');
	expect(argsRegion.classList.contains('scroll')).toBe(true);
	expect(argsRegion.getAttribute('tabindex')).toBe('0');
	expect(argsRegion.textContent).toContain('"limit": 20');
});
