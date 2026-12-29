import { goto } from '$app/navigation';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import { createSubscriber } from 'svelte/reactivity';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import Frame from '#lib/components/Frame.svelte';
import type { McpCallOutcome } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { MCP_TOOLS } from '#lib/mcp-call-filters.ts';
import McpCalls from '../routes/mcp-calls/+page.svelte';
import { at, ME, OTHER, sent, signedIn, unavailable } from './backend.ts';
import { choose, press, submit, type, visibleText } from './page.ts';

const nav = vi.hoisted(() => {
	let current = new URL('http://localhost/mcp-calls');
	let notify: (() => void) | undefined;
	return {
		get current() {
			return current;
		},
		setNotify(fn: (() => void) | undefined) {
			notify = fn;
		},
		set(href: string) {
			current = new URL(href, 'http://localhost');
			notify?.();
		}
	};
});

const subscribe = createSubscriber((update) => {
	nav.setNotify(update);
	return () => nav.setNotify(undefined);
});

vi.mock('$app/state', () => ({
	page: {
		get url() {
			subscribe();
			return nav.current;
		}
	}
}));

const NOW = new Date('2026-12-27T02:55:00Z');
const TOKEN_A = '01955555-5555-7555-8555-555555555555';
const TOKEN_B = '01955555-5555-7555-8555-555555555556';
const children = createRawSnippet(() => ({ render: () => '<p>Inside</p>' }));
const encoder = new TextEncoder();

type OutcomeCase = Exclude<McpCallOutcome['kind']['case'], undefined>;

function jsonBytes(value: unknown): Uint8Array {
	return encoder.encode(JSON.stringify(value));
}

function outcome(kind: OutcomeCase): { kind: { case: OutcomeCase; value: Record<string, never> } } {
	return { kind: { case: kind, value: {} } };
}

beforeEach(() => {
	nav.set('/mcp-calls');
	vi.mocked(goto).mockClear();
});

afterEach(() => {
	vi.useRealTimers();
});

test('navigation rail shows MCP calls next to MCP tokens only with ListMcpCalls', async () => {
	await signedIn(['ListMcpTokens', 'ListMcpCalls']);
	const allowed = render(Frame, { children });
	const links = screen.getAllByRole('link').map((link) => ({
		label: link.textContent?.trim(),
		href: link.getAttribute('href')
	}));
	const tokensIndex = links.findIndex((link) => link.label === 'MCP tokens');
	const callsIndex = links.findIndex((link) => link.label === 'MCP calls');
	expect(tokensIndex).toBeGreaterThan(-1);
	expect(callsIndex).toBe(tokensIndex + 1);
	expect(links[callsIndex]?.href).toBe('/mcp-calls');
	allowed.unmount();

	await signedIn(['ListMcpTokens']);
	render(Frame, { children });
	expect(screen.queryByRole('link', { name: 'MCP calls' })).toBeNull();
});

test('without ListMcpCalls the page shows the permission gate and does not fetch', async () => {
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn([], { listMcpCalls });
	render(McpCalls);
	expect(screen.getByText(/You need the/)).toBeTruthy();
	expect(screen.getByText('ListMcpCalls')).toBeTruthy();
	expect(listMcpCalls).not.toHaveBeenCalled();
});

test('renders calls newest first with badges, metadata, and redacted args', async () => {
	vi.useFakeTimers();
	vi.setSystemTime(NOW);
	const listMcpCalls = vi.fn(() => ({
		calls: [
			{
				id: 7n,
				tokenPublicId: TOKEN_A,
				tokenName: 'ops-readonly',
				adminPublicId: ME,
				tool: 'get_solvency',
				arguments: jsonBytes({
					token: 'serialmint_mcp_secretvalue123',
					invoice: 'lnbc100n1p0abcdefghijklmnopqrstuvwxyz',
					email: 'operator@example.com',
					proof: 'cashuAsecretproofvalue',
					limit: 20
				}),
				commit: 'abcdef1234567890abcdef1234567890',
				traceId: new Uint8Array([0xde, 0xad, 0xbe, 0xef, 0x01, 0x02, 0x03, 0x04]),
				at: at('2026-12-27T02:54:12Z'),
				outcome: outcome('answered')
			},
			{
				id: 6n,
				tokenPublicId: TOKEN_B,
				tokenName: 'ci-audit',
				adminPublicId: OTHER,
				tool: 'list_keysets',
				arguments: jsonBytes({ activeOnly: 'bad' }),
				at: at('2026-12-27T02:51:04Z'),
				outcome: outcome('invalidArguments')
			},
			{
				id: 5n,
				tokenPublicId: TOKEN_B,
				tokenName: 'ci-audit',
				adminPublicId: OTHER,
				tool: 'list_pending_melts',
				arguments: new Uint8Array(),
				at: at('2026-12-27T02:49:00Z'),
				outcome: outcome('refused')
			},
			{
				id: 4n,
				tokenPublicId: TOKEN_B,
				tokenName: 'ci-audit',
				adminPublicId: OTHER,
				tool: 'get_controls',
				arguments: jsonBytes({}),
				at: at('2026-12-27T02:47:39Z'),
				outcome: outcome('forbidden')
			},
			{
				id: 3n,
				tokenPublicId: TOKEN_B,
				tokenName: 'ci-audit',
				adminPublicId: OTHER,
				tool: 'list_crons',
				arguments: new Uint8Array([0xff, 0xfe, 0x00, 0xab]),
				at: at('2026-12-27T02:45:00Z'),
				outcome: outcome('failed')
			},
			{
				id: 2n,
				tokenPublicId: TOKEN_B,
				tokenName: 'ci-audit',
				adminPublicId: OTHER,
				tool: 'get_activity',
				arguments: new Uint8Array(),
				at: at('2026-12-27T02:44:00Z'),
				outcome: undefined
			},
			{
				id: 1n,
				tokenPublicId: TOKEN_B,
				tokenName: 'ci-audit',
				adminPublicId: OTHER,
				tool: 'list_dead_messages',
				arguments: new Uint8Array(),
				at: at('2026-12-27T02:43:00Z'),
				outcome: { kind: { case: undefined } }
			}
		]
	}));

	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await screen.findByText('ops-readonly');

	expect(sent(listMcpCalls)).toMatchObject({
		order: { direction: { case: 'desc', value: {} } },
		tools: [],
		outcomes: []
	});

	expect(document.body.textContent).toContain('Times are in UTC · Now: 2026-12-27 02:55 UTC');

	const region = screen.getByRole('region', { name: 'MCP calls table' });
	expect(region.classList.contains('scroll')).toBe(true);
	expect(region.getAttribute('tabindex')).toBe('0');

	const rows = within(region).getAllByRole('row').slice(1);
	expect(rows).toHaveLength(7);

	const [firstRow, secondRow, thirdRow, fourthRow, fifthRow, sixthRow, seventhRow] = rows;
	if (!firstRow || !secondRow || !thirdRow || !fourthRow || !fifthRow || !sixthRow || !seventhRow) {
		throw new Error('expected seven call rows');
	}
	expect(firstRow.textContent).toContain('2026-12-27 02:54:12 UTC');
	expect(firstRow.textContent).toContain('ops-readonly');
	expect(firstRow.textContent).toContain('commit');
	expect(firstRow.textContent).toContain('trace');
	expect(firstRow.textContent).toContain('deadbeef01020304');
	expect(
		within(firstRow).getByRole('button', { name: 'Copy token ID for ops-readonly call 7' })
	).toBeTruthy();
	expect(
		within(firstRow).getByRole('button', { name: 'Copy admin ID for ops-readonly call 7' })
	).toBeTruthy();
	expect(
		within(secondRow).getByRole('button', { name: 'Copy token ID for ci-audit call 6' })
	).toBeTruthy();
	expect(
		within(thirdRow).getByRole('button', { name: 'Copy token ID for ci-audit call 5' })
	).toBeTruthy();

	expect(within(firstRow).getByText('Answered').closest('.badge')?.className).toContain('good');
	expect(within(secondRow).getByText('Invalid arguments').closest('.badge')?.className).toContain(
		'warn'
	);
	expect(within(thirdRow).getByText('Refused').closest('.badge')?.className).toContain('warn');
	expect(within(fourthRow).getByText('Forbidden').closest('.badge')?.className).toContain('bad');
	expect(within(fifthRow).getByText('Failed').closest('.badge')?.className).toContain('bad');
	expect(within(sixthRow).getByText('Unanswered').closest('.badge')?.className).toContain('warn');
	expect(within(seventhRow).getByText('Unknown').closest('.badge')?.className).toContain('plain');

	const summaries = [...region.querySelectorAll('summary')];
	const summaryNames = summaries.map((summary) => summary.textContent?.trim() ?? '');
	for (const summary of summaries) {
		expect(visibleText(summary)).toBe('Show arguments');
	}
	expect(summaryNames).toEqual([
		'Show arguments for get_solvency call 7',
		'Show arguments for list_keysets call 6',
		'Show arguments for list_crons call 3'
	]);
	expect(new Set(summaryNames).size).toBe(3);

	const firstSummary = firstRow.querySelector('summary');
	const fifthSummary = fifthRow.querySelector('summary');
	expect(firstSummary?.textContent?.trim()).toBe('Show arguments for get_solvency call 7');
	expect(fifthSummary?.textContent?.trim()).toBe('Show arguments for list_crons call 3');

	const details = firstRow.querySelector('details');
	expect(details).not.toBeNull();
	expect(details?.open).toBe(false);
	if (!firstSummary || !fifthSummary) {
		throw new Error('expected summary elements for rows with arguments');
	}
	await fireEvent.click(firstSummary);
	const preText = firstRow.querySelector('pre')?.textContent ?? '';
	expect(preText).toContain('"token": "[redacted]"');
	expect(preText).toContain('"invoice": "[redacted]"');
	expect(preText).toContain('"email": "o***@example.com"');
	expect(preText).toContain('"proof": "[redacted]"');
	expect(preText).toContain('"limit": 20');
	expect(preText).not.toContain('serialmint_mcp_secretvalue123');
	expect(preText).not.toContain('lnbc100n1');
	expect(preText).not.toContain('operator@example.com');
	expect(preText).not.toContain('cashuAsecretproofvalue');

	expect(thirdRow.querySelector('details')).toBeNull();
	expect(within(thirdRow).getByText('None')).toBeTruthy();

	expect(fourthRow.querySelector('details')).toBeNull();
	expect(within(fourthRow).getByText('None')).toBeTruthy();

	await fireEvent.click(fifthSummary);
	expect(fifthRow.querySelector('pre')?.textContent).toBe('0xfffe00ab');
});

test('filters submit matching ListMcpCallsRequest fields and Clear resets them', async () => {
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await screen.findByRole('button', { name: 'Search' });

	const form = screen.getByRole('form', { name: 'Search MCP calls' });
	const toolSelect = within(form).getByLabelText<HTMLSelectElement>('Tool');
	expect([...toolSelect.options].map((option) => option.value)).toEqual(['', ...MCP_TOOLS]);
	expect(toolSelect.options[0]?.textContent?.trim()).toBe('Any');

	const actionButtons = within(form)
		.getAllByRole('button')
		.map((button) => button.textContent?.trim());
	expect(actionButtons).toEqual(['Clear', 'Search']);

	expect(within(form).getByLabelText<HTMLInputElement>('Token ID').placeholder).toBe('');
	await type('Token ID', `  ${TOKEN_A}  `, form);
	await choose('Tool', 'get_solvency', form);
	await choose('Outcome', 'invalidArguments', form);
	await type('From (UTC)', '2026-12-27T01:00', form);
	await type('To (UTC)', '2026-12-27T02:00', form);
	await submit(form.parentElement ?? document.body);

	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(2));
	expect(sent(listMcpCalls, 1)).toMatchObject({
		order: { direction: { case: 'desc', value: {} } },
		tokenPublicId: TOKEN_A,
		tools: ['get_solvency'],
		outcomes: [{ kind: { case: 'invalidArguments', value: {} } }],
		from: at('2026-12-27T01:00:00Z'),
		to: at('2026-12-27T02:00:00Z')
	});
	expect(goto).toHaveBeenLastCalledWith(
		`/mcp-calls?token=${TOKEN_A}&tool=get_solvency&outcome=invalidArguments` +
			'&from=2026-12-27T01%3A00&to=2026-12-27T02%3A00',
		{ reset: false }
	);

	await press('Clear', form);
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(3));
	expect(goto).toHaveBeenLastCalledWith('/mcp-calls', { reset: false });
	const cleared = sent(listMcpCalls, 2) as Record<string, unknown>;
	expect(cleared).toMatchObject({
		order: { direction: { case: 'desc', value: {} } },
		tools: [],
		outcomes: []
	});
	expect(cleared.tokenPublicId).toBeUndefined();
	expect(cleared.from).toBeUndefined();
	expect(cleared.to).toBeUndefined();
	expect(within(form).getByLabelText<HTMLInputElement>('Token ID').value).toBe('');
	expect(within(form).getByLabelText<HTMLSelectElement>('Tool').value).toBe('');
	expect(within(form).getByLabelText<HTMLSelectElement>('Outcome').value).toBe('');
	expect(within(form).getByLabelText<HTMLInputElement>('From (UTC)').value).toBe('');
	expect(within(form).getByLabelText<HTMLInputElement>('To (UTC)').value).toBe('');
});

test('inverted UTC range shows alert and blocks listMcpCalls submission', async () => {
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(1));

	const form = screen.getByRole('form', { name: 'Search MCP calls' });
	await type('From (UTC)', '2026-12-27T03:00', form);
	await type('To (UTC)', '2026-12-27T02:00', form);
	await submit(form.parentElement ?? document.body);

	const alert = screen.getByRole('alert');
	expect(alert.textContent).toContain('From (UTC) must be at or before To (UTC).');
	expect(listMcpCalls).toHaveBeenCalledTimes(1);

	await type('To (UTC)', '2026-12-27T04:00', form);
	expect(screen.queryByRole('alert')).toBeNull();
	await type('To (UTC)', '2026-12-27T02:00', form);
	expect(screen.queryByRole('alert')).toBeNull();

	const invalid = new Event('invalid', { cancelable: true });
	await fireEvent(within(form).getByLabelText('From (UTC)'), invalid);
	expect(invalid.defaultPrevented).toBe(true);
	expect(screen.getByRole('alert').textContent).toContain('From (UTC) must be at or before');
	expect(listMcpCalls).toHaveBeenCalledTimes(1);
});

test('Load more appends older pages via before cursor and Refresh keeps filters', async () => {
	const listMcpCalls = vi
		.fn()
		.mockResolvedValueOnce({
			calls: [
				{
					id: 20n,
					tokenPublicId: 'tok_a',
					tokenName: 'ops-readonly',
					adminPublicId: ME,
					tool: 'get_solvency',
					arguments: jsonBytes({ page: 1 }),
					at: at('2026-12-27T02:54:00Z'),
					outcome: { kind: { case: 'answered', value: {} } }
				}
			],
			nextBefore: 20n
		})
		.mockResolvedValueOnce({
			calls: [
				{
					id: 19n,
					tokenPublicId: 'tok_a',
					tokenName: 'ops-readonly',
					adminPublicId: ME,
					tool: 'list_keysets',
					arguments: jsonBytes({ page: 2 }),
					at: at('2026-12-27T02:50:00Z'),
					outcome: { kind: { case: 'refused', value: {} } }
				}
			],
			nextBefore: undefined
		})
		.mockResolvedValueOnce({
			calls: [
				{
					id: 21n,
					tokenPublicId: 'tok_filtered',
					tokenName: 'ci-audit',
					adminPublicId: ME,
					tool: 'get_controls',
					arguments: jsonBytes({ filtered: true }),
					at: at('2026-12-27T02:55:00Z'),
					outcome: { kind: { case: 'forbidden', value: {} } }
				}
			],
			nextBefore: undefined
		})
		.mockResolvedValueOnce({
			calls: [
				{
					id: 22n,
					tokenPublicId: 'tok_filtered',
					tokenName: 'ci-audit',
					adminPublicId: ME,
					tool: 'get_controls',
					arguments: jsonBytes({ refreshed: true }),
					at: at('2026-12-27T02:56:00Z'),
					outcome: { kind: { case: 'forbidden', value: {} } }
				}
			],
			nextBefore: undefined
		});

	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	const region = await screen.findByRole('region', { name: 'MCP calls table' });
	expect(within(region).getByText('get_solvency')).toBeTruthy();

	await press('Load more');
	await within(region).findByText('list_keysets');
	expect(within(region).getByText('get_solvency')).toBeTruthy();
	expect(sent(listMcpCalls, 1)).toMatchObject({ before: 20n });

	const form = screen.getByRole('form', { name: 'Search MCP calls' });
	await type('Token ID', TOKEN_B, form);
	await choose('Outcome', 'forbidden', form);
	await submit(form.parentElement ?? document.body);
	await screen.findByText('ci-audit');

	await press('Refresh');
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(4));
	const refreshed = sent(listMcpCalls, 3) as Record<string, unknown>;
	expect(refreshed).toMatchObject({
		tokenPublicId: TOKEN_B,
		outcomes: [{ kind: { case: 'forbidden', value: {} } }]
	});
	expect(refreshed.before).toBeUndefined();
});

test('initializes controls and query from URL search parameters', async () => {
	nav.set(
		`/mcp-calls?token=${TOKEN_A}&tool=get_solvency&outcome=failed` +
			'&from=2026-12-24T00:00&to=2026-12-24T12:00'
	);
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);

	await screen.findByRole('button', { name: 'Search' });
	expect(listMcpCalls).toHaveBeenCalledTimes(1);
	expect((screen.getByLabelText('Token ID') as HTMLInputElement).value).toBe(TOKEN_A);
	expect((screen.getByLabelText('Tool') as HTMLSelectElement).value).toBe('get_solvency');
	expect((screen.getByLabelText('Outcome') as HTMLSelectElement).value).toBe('failed');
	expect((screen.getByLabelText('From (UTC)') as HTMLInputElement).value).toBe('2026-12-24T00:00');
	expect((screen.getByLabelText('To (UTC)') as HTMLInputElement).value).toBe('2026-12-24T12:00');
	expect(screen.queryByRole('status')).toBeNull();
	expect(sent(listMcpCalls, 0)).toMatchObject({
		tokenPublicId: TOKEN_A,
		tools: ['get_solvency'],
		outcomes: [{ kind: { case: 'failed', value: {} } }],
		from: at('2026-12-24T00:00:00Z'),
		to: at('2026-12-24T12:00:00Z')
	});
});

test('reacts to Back and Forward URL navigation', async () => {
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(1));

	nav.set(`/mcp-calls?token=${TOKEN_B}&tool=list_keysets&outcome=refused`);
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(2));
	expect((screen.getByLabelText('Token ID') as HTMLInputElement).value).toBe(TOKEN_B);
	expect((screen.getByLabelText('Tool') as HTMLSelectElement).value).toBe('list_keysets');
	expect((screen.getByLabelText('Outcome') as HTMLSelectElement).value).toBe('refused');
	expect(sent(listMcpCalls, 1)).toMatchObject({
		tokenPublicId: TOKEN_B,
		tools: ['list_keysets'],
		outcomes: [{ kind: { case: 'refused', value: {} } }]
	});
});

test('editing filters shows drift banner, guards Load more, and Discard skips RPC', async () => {
	const listMcpCalls = vi.fn(() => ({
		calls: [
			{
				id: 10n,
				tokenPublicId: TOKEN_A,
				tokenName: 'ops-readonly',
				adminPublicId: ME,
				tool: 'get_solvency',
				arguments: jsonBytes({}),
				at: at('2026-12-27T02:54:00Z'),
				outcome: outcome('answered')
			}
		],
		nextBefore: 10n
	}));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await screen.findByText('ops-readonly');
	expect(screen.queryByRole('status')).toBeNull();
	expect(screen.getByRole('button', { name: 'Load more' })).toHaveProperty('disabled', false);

	await choose('Outcome', 'failed');
	const banner = screen.getByRole('status');
	expect(banner.textContent).toContain('Filter changes are not applied yet.');
	const loadMoreDisabled = screen.getByRole<HTMLButtonElement>('button', { name: 'Load more' });
	expect(loadMoreDisabled.disabled).toBe(true);
	const noteId = loadMoreDisabled.getAttribute('aria-describedby');
	expect(noteId).toBeTruthy();
	const note = noteId === null ? null : document.getElementById(noteId);
	expect(note?.textContent?.trim()).toBe('Apply or discard filter changes to load more rows.');

	await press('Discard', banner);
	expect(screen.queryByRole('status')).toBeNull();
	expect((screen.getByLabelText('Outcome') as HTMLSelectElement).value).toBe('');
	const loadMoreAfter = screen.getByRole<HTMLButtonElement>('button', { name: 'Load more' });
	expect(loadMoreAfter.disabled).toBe(false);
	expect(loadMoreAfter.getAttribute('aria-describedby')).toBeNull();
	expect(listMcpCalls).toHaveBeenCalledTimes(1);

	await choose('Tool', 'get_controls');
	await press('Apply changes');
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(2));
	expect(screen.queryByRole('status')).toBeNull();
	expect(sent(listMcpCalls, 1)).toMatchObject({ tools: ['get_controls'] });
});

test('ignores unknown tool and inverted URL range instead of sending invalid RPC', async () => {
	nav.set('/mcp-calls?tool=unknown_tool&from=2026-12-25T12:00&to=2026-12-24T12:00');
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);

	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(1));
	expect((screen.getByLabelText('Tool') as HTMLSelectElement).value).toBe('');
	expect((screen.getByLabelText('From (UTC)') as HTMLInputElement).value).toBe('');
	expect((screen.getByLabelText('To (UTC)') as HTMLInputElement).value).toBe('');
	expect(sent(listMcpCalls, 0)).toMatchObject({ tools: [] });
	expect(sent(listMcpCalls, 0)).not.toHaveProperty('from', expect.anything());
	expect(sent(listMcpCalls, 0)).not.toHaveProperty('to', expect.anything());
});

test('repeated Search and Clear with unchanged filters skip duplicate goto calls', async () => {
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await screen.findByRole('button', { name: 'Search' });

	await press('Search');
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(2));
	expect(goto).not.toHaveBeenCalled();

	await press('Clear');
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(3));
	expect(goto).not.toHaveBeenCalled();
});

test('does not claim Discard enables Load more after a failed refresh', async () => {
	let fail = false;
	const listMcpCalls = vi.fn(() =>
		fail
			? unavailable()
			: {
					calls: [
						{
							id: 10n,
							tokenPublicId: TOKEN_A,
							tokenName: 'ops-readonly',
							adminPublicId: ME,
							tool: 'get_solvency',
							arguments: jsonBytes({}),
							at: at('2026-12-27T02:54:00Z'),
							outcome: outcome('answered')
						}
					],
					nextBefore: 10n
				}
	);
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await screen.findByText('ops-readonly');

	fail = true;
	await press('Refresh');
	await screen.findByRole('alert');

	await choose('Outcome', 'failed');
	const loadMore = screen.getByRole<HTMLButtonElement>('button', { name: 'Load more' });
	expect(loadMore.disabled).toBe(false);
	expect(loadMore.getAttribute('aria-disabled')).toBe('true');
	expect(screen.queryByText('Apply or discard filter changes to load more rows.')).toBeNull();
});

test('handles goto rejection and remains syncable on subsequent URL navigation', async () => {
	vi.mocked(goto).mockRejectedValueOnce(new Error('cancelled'));
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await screen.findByRole('button', { name: 'Search' });

	await choose('Tool', 'get_solvency');
	await press('Search');
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(2));

	nav.set('/mcp-calls?tool=get_solvency');
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(3));
});

test('arguments summary omits blank tool names without doubling spaces', async () => {
	await signedIn(['ListMcpCalls'], {
		listMcpCalls: () => ({
			calls: [
				{
					id: 99n,
					tokenPublicId: TOKEN_A,
					tokenName: 'ops-readonly',
					adminPublicId: ME,
					tool: '   ',
					arguments: jsonBytes({ limit: 5 }),
					at: at('2026-12-27T02:54:12Z'),
					outcome: outcome('answered')
				}
			]
		})
	});

	const { container } = render(McpCalls);
	await screen.findByText('ops-readonly');

	const summary = container.querySelector('summary');
	expect(summary).not.toBeNull();
	if (summary === null) throw new Error('expected arguments summary');
	expect(visibleText(summary)).toBe('Show arguments');
	expect(summary.textContent?.trim()).toBe('Show arguments for call 99');
});

test('stale goto rejection from an earlier search does not clobber a newer sync', async () => {
	const firstGoto = Promise.withResolvers<void>();
	const secondGoto = Promise.withResolvers<void>();
	vi.mocked(goto).mockReturnValueOnce(firstGoto.promise).mockReturnValueOnce(secondGoto.promise);
	const listMcpCalls = vi.fn(() => ({ calls: [] }));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	render(McpCalls);
	await screen.findByRole('button', { name: 'Search' });

	await choose('Tool', 'get_solvency');
	await press('Search');
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(2));

	await choose('Tool', 'get_controls');
	await press('Search');
	await waitFor(() => expect(listMcpCalls).toHaveBeenCalledTimes(3));

	firstGoto.reject(new Error('superseded'));
	await Promise.resolve();
	await Promise.resolve();

	await choose('Outcome', 'failed');
	secondGoto.resolve();
	nav.set('/mcp-calls?tool=get_controls');
	await Promise.resolve();

	expect(listMcpCalls).toHaveBeenCalledTimes(3);
	expect((screen.getByLabelText('Outcome') as HTMLSelectElement).value).toBe('failed');
	expect(screen.getByRole('status')).toBeTruthy();
});

test('redacts invalid JSON UTF-8 arguments as text instead of leaking raw hex', async () => {
	const rawSecret = 'token=serialmint_mcp_secretvalue123 operator@example.com';
	const listMcpCalls = vi.fn(() => ({
		calls: [
			{
				id: 9n,
				tokenPublicId: TOKEN_A,
				tokenName: 'ops-readonly',
				adminPublicId: ME,
				tool: 'get_solvency',
				arguments: encoder.encode(rawSecret),
				at: at('2026-12-27T02:54:00Z'),
				outcome: outcome('invalidArguments')
			}
		]
	}));
	await signedIn(['ListMcpCalls'], { listMcpCalls });
	const { container } = render(McpCalls);
	await screen.findByText('ops-readonly');

	const summary = container.querySelector('summary');
	expect(summary).not.toBeNull();
	if (summary === null) throw new Error('expected arguments summary');
	await fireEvent.click(summary);
	const preText = container.querySelector('pre')?.textContent ?? '';
	expect(preText).toContain('token=[redacted]');
	expect(preText).toContain('o***@example.com');
	expect(preText).not.toContain('serialmint_mcp_secretvalue123');
	expect(preText).not.toMatch(/^0x[0-9a-f]+$/);
});
