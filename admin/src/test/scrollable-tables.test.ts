import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { create } from '@bufbuild/protobuf';
import { ESLint } from 'eslint';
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

const ADMIN_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const SRC_ROOT = resolve(ADMIN_ROOT, 'src');
const SVELTE_DIRS_MAX = 64;
const SVELTE_FILES_MAX = 512;
const RAW_CLASS_SCROLL = new RegExp(
	[
		'\\bclass\\s*=\\s*(?:',
		'"(?:[^"]*\\s)?scroll(?:\\s[^"]*)?"|',
		"'(?:[^']*\\s)?scroll(?:\\s[^']*)?'|",
		'scroll(?=[\\s/>]))'
	].join('')
);
const DIRECTIVE_CLASS_SCROLL = /(?:^|[\s<])class:scroll(?=[\s=/>|]|$)/;
const RAW_HORIZONTAL_OVERFLOW =
	/(?:^|[;{"'\s])(?:overflow-x|overflow-inline|overflow)\s*:\s*(?:auto|scroll)(?=[\s;!}"']|$)/g;
const FRAME_MOBILE_NAV_OVERFLOW = /(?:^|\n)\s*nav\s*\{[^}]*\boverflow-x\s*:\s*auto\s*;[^}]*\}/;

function assert(condition: boolean, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

function listSvelteFiles(rootDir: string): string[] {
	assert(rootDir.trim() !== '', 'rootDir must be non-empty');
	const queue: string[] = [rootDir];
	const files: string[] = [];
	let dirsVisited = 0;

	while (queue.length > 0) {
		dirsVisited += 1;
		assert(dirsVisited <= SVELTE_DIRS_MAX, `exceeded directory scan bound (${SVELTE_DIRS_MAX})`);
		const current = queue.pop();
		assert(current !== undefined, 'directory queue must yield a path');
		for (const entry of readdirSync(current, { withFileTypes: true })) {
			const full = join(current, entry.name);
			if (entry.isDirectory()) {
				queue.push(full);
			} else if (entry.isFile() && entry.name.endsWith('.svelte')) {
				files.push(full);
				assert(files.length <= SVELTE_FILES_MAX, `exceeded file scan bound (${SVELTE_FILES_MAX})`);
			}
		}
	}

	assert(files.length > 0, 'expected at least one Svelte file under src/');
	return files.sort();
}

function countHorizontalOverflow(source: string): number {
	return Array.from(source.matchAll(RAW_HORIZONTAL_OVERFLOW)).length;
}

function findScrollViolations(relPath: string, source: string): string[] {
	const normalized = relPath.replaceAll('\\', '/');
	assert(normalized.trim() !== '', 'relPath must be non-empty');
	assert(!normalized.startsWith('/'), 'relPath must be relative to src/');
	if (normalized === 'lib/components/ScrollRegion.svelte') return [];

	const violations: string[] = [];
	if (RAW_CLASS_SCROLL.test(source) || DIRECTIVE_CLASS_SCROLL.test(source)) {
		violations.push(`${normalized}: raw scroll class markup outside ScrollRegion.svelte`);
	}
	const overflowCount = countHorizontalOverflow(source);
	const allowedFrameNav =
		normalized === 'lib/components/Frame.svelte' &&
		overflowCount === 1 &&
		FRAME_MOBILE_NAV_OVERFLOW.test(source);
	if (overflowCount > 0 && !allowedFrameNav) {
		violations.push(`${normalized}: raw horizontal overflow CSS outside ScrollRegion.svelte`);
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

	const dedupedRendered = render(ScrollRegion, {
		as: 'code',
		class: '  meta-value   scroll   meta-value  ',
		label: 'Deduped class',
		children: snippet
	});
	const dedupedRegion = screen.getByRole('region', { name: 'Deduped class' });
	expect(dedupedRegion.className).toBe('scroll meta-value');
	dedupedRendered.unmount();

	expect(() =>
		render(ScrollRegion, {
			class: 42,
			label: 'Invalid class',
			children: snippet
		} as unknown as ComponentProps<typeof ScrollRegion>)
	).toThrow('ScrollRegion requires class to be a string.');
});

test('app.css styles code.scroll as a block scroll container', () => {
	const appCss = readFileSync(resolve(SRC_ROOT, 'app.css'), 'utf8');
	const scrollRule = appCss.match(/(?:^|\n)\.scroll\s*\{([^}]*)\}/)?.[1] ?? '';
	expect(scrollRule).toMatch(/overflow-x:\s*auto;/);
	expect(scrollRule).toMatch(/min-width:\s*0;/);
	const codeScrollRule = appCss.match(/(?:^|\n)code\.scroll\s*\{([^}]*)\}/)?.[1] ?? '';
	expect(codeScrollRule).toMatch(/display:\s*block;/);
});

test('static guardrail rejects raw scroll class and horizontal overflow across src', () => {
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<div class="scroll"><table /></div>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<div class=scroll><table /></div>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<pre class="setup scroll">x</pre>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<div class:scroll={wide}></div>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<div class="scroll-hint"></div>')
	).toHaveLength(0);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<div class:scroll-locked={wide}></div>')
	).toHaveLength(0);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<style>.x { overflow-x: auto; }</style>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<style>.x { overflow-inline: auto; }</style>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<style>.x { overflow: auto hidden; }</style>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<div style="overflow-x: auto"></div>')
	).toHaveLength(1);
	expect(
		findScrollViolations('routes/demo/+page.svelte', '<style>.x { overflow: hidden auto; }</style>')
	).toHaveLength(0);
	expect(
		findScrollViolations('lib/components/Panel.svelte', '<style>.x { overflow-x: scroll; }</style>')
	).toHaveLength(1);
	expect(
		findScrollViolations(
			'lib/components/Frame.svelte',
			'<style>.other { overflow-x: auto; }</style>'
		)
	).toHaveLength(1);
	expect(
		findScrollViolations(
			'lib/components/Frame.svelte',
			'<style>nav { overflow-x: auto; } .extra { overflow-x: auto; }</style>'
		)
	).toHaveLength(1);
	expect(
		findScrollViolations('lib/components/ScrollRegion.svelte', '<div class="scroll"></div>')
	).toHaveLength(0);

	const svelteFiles = listSvelteFiles(SRC_ROOT);
	const relativeFiles = svelteFiles.map((file) => relative(SRC_ROOT, file).replaceAll('\\', '/'));
	expect(relativeFiles).toContain('lib/components/ScrollRegion.svelte');
	expect(relativeFiles.some((file) => file.startsWith('routes/'))).toBe(true);
	const violations = svelteFiles.flatMap((file) =>
		findScrollViolations(relative(SRC_ROOT, file), readFileSync(file, 'utf8'))
	);
	expect(violations).toEqual([]);
});

test('ESLint guardrail rejects raw scroll class in static and dynamic Svelte forms', async () => {
	const eslint = new ESLint({ cwd: ADMIN_ROOT });
	const cases: ReadonlyArray<readonly [string, boolean, string?]> = [
		['<div class="scroll"></div>', true],
		['<div class="foo scroll bar"></div>', true],
		['<script>let scroll = true;</script><div class:scroll></div>', true],
		['<script>let x = true;</script><div class:scroll={x}></div>', true],
		['<div class={"scroll"}></div>', true],
		['<div class={`foo scroll`}></div>', true],
		['<div class={["scroll", "other"]}></div>', true],
		['<script>let wide = true;</script><div class={["a", { scroll: wide }]}></div>', true],
		['<script>let scroll = true;</script><div class={{ scroll }}></div>', true],
		['<div class={{ "foo scroll": true }}></div>', true],
		['<script>let ok = true;</script><div class={ok ? "scroll" : ""}></div>', true],
		['<script>let ok = true;</script><div class={[ok && "scroll"]}></div>', true],
		['<div class="scroll-hint"></div>', false],
		['<script>let x = true;</script><div class:scroll-locked={x}></div>', false],
		['<script>let m = "a";</script><div class={m === "scroll" ? "a" : "b"}></div>', false],
		['<div class="scroll"></div>', false, 'src/lib/components/ScrollRegion.svelte']
	];

	for (const [source, shouldReject, filePath = 'src/routes/demo/+page.svelte'] of cases) {
		const [result] = await eslint.lintText(source, { filePath });
		assert(result !== undefined, 'ESLint must return a result');
		const restricted = result.messages.filter((msg) => msg.ruleId === 'no-restricted-syntax');
		expect(restricted.length > 0, `case: ${source}`).toBe(shouldReject);
	}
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
