import { describe, expect, test } from 'vitest';
import {
	DEFAULT_MCP_CALL_FILTERS,
	MCP_CALL_OUTCOMES,
	MCP_TOOLS,
	applyMcpCallFilters,
	mcpCallFiltersDirty,
	mcpCallFiltersHref,
	normalizeMcpCallFilters,
	parseMcpCallFilters,
	serializeMcpCallFilters
} from '#lib/mcp-call-filters.ts';
import type { McpCallFilters } from '#lib/mcp-call-filters.ts';

describe('parseMcpCallFilters', () => {
	test('returns defaults for empty query parameters', () => {
		expect(parseMcpCallFilters(new URLSearchParams())).toEqual(DEFAULT_MCP_CALL_FILTERS);
	});

	test('parses valid values for all five filter fields', () => {
		const params = new URLSearchParams({
			token: '  tok_1234  ',
			tool: 'get_solvency',
			outcome: 'failed',
			from: '2026-12-24T00:00',
			to: '2026-12-24T12:30'
		});
		expect(parseMcpCallFilters(params)).toEqual({
			token: 'tok_1234',
			tool: 'get_solvency',
			outcome: 'failed',
			from: '2026-12-24T00:00',
			to: '2026-12-24T12:30'
		});
	});

	test('accepts every known read-only MCP tool and outcome', () => {
		expect(MCP_TOOLS).toEqual([
			'get_solvency',
			'get_activity',
			'list_pending_melts',
			'list_keysets',
			'list_crons',
			'list_dead_messages',
			'list_admin_logs',
			'get_controls'
		]);
		for (const tool of MCP_TOOLS) {
			expect(parseMcpCallFilters(new URLSearchParams({ tool })).tool).toBe(tool);
		}
		for (const outcome of MCP_CALL_OUTCOMES) {
			expect(parseMcpCallFilters(new URLSearchParams({ outcome })).outcome).toBe(outcome);
		}
	});

	test('ignores unknown tools, invalid outcomes, and malformed timestamps', () => {
		const params = new URLSearchParams({
			token: 'tok_9',
			tool: 'not_a_real_tool',
			outcome: 'maybe',
			from: 'yesterday',
			to: '2026-99-99T99:99'
		});
		expect(parseMcpCallFilters(params)).toEqual({
			token: 'tok_9',
			tool: '',
			outcome: '',
			from: '',
			to: ''
		});
	});

	test('drops inverted time ranges while keeping equal bounds', () => {
		const inverted = parseMcpCallFilters(
			new URLSearchParams({ from: '2026-12-25T12:00', to: '2026-12-24T12:00' })
		);
		expect(inverted.from).toBe('');
		expect(inverted.to).toBe('');

		const equal = parseMcpCallFilters(
			new URLSearchParams({ from: '2026-12-24T12:00', to: '2026-12-24T12:00' })
		);
		expect(equal.from).toBe('2026-12-24T12:00');
		expect(equal.to).toBe('2026-12-24T12:00');
	});
});

describe('serializeMcpCallFilters and mcpCallFiltersHref', () => {
	test('omits all default values', () => {
		expect(serializeMcpCallFilters(DEFAULT_MCP_CALL_FILTERS).toString()).toBe('');
		expect(mcpCallFiltersHref(DEFAULT_MCP_CALL_FILTERS)).toBe('/mcp-calls');
	});

	test('serializes non-default values and trims token ID', () => {
		const filters: McpCallFilters = {
			token: ' tok_abc ',
			tool: 'list_keysets',
			outcome: 'invalidArguments',
			from: '2026-12-25T01:00',
			to: '2026-12-25T02:00'
		};
		const params = serializeMcpCallFilters(filters);
		expect(params.get('token')).toBe('tok_abc');
		expect(params.get('tool')).toBe('list_keysets');
		expect(params.get('outcome')).toBe('invalidArguments');
		expect(params.get('from')).toBe('2026-12-25T01:00');
		expect(params.get('to')).toBe('2026-12-25T02:00');
		expect(parseMcpCallFilters(params)).toEqual({ ...filters, token: 'tok_abc' });
	});

	test('builds token deep-link hrefs', () => {
		expect(mcpCallFiltersHref({ ...DEFAULT_MCP_CALL_FILTERS, token: 'tok_9f2a8c1b' })).toBe(
			'/mcp-calls?token=tok_9f2a8c1b'
		);
	});

	test('omits inverted time bounds when serializing', () => {
		const filters: McpCallFilters = {
			...DEFAULT_MCP_CALL_FILTERS,
			from: '2026-12-25T12:00',
			to: '2026-12-24T12:00'
		};
		expect(serializeMcpCallFilters(filters).toString()).toBe('');
		expect(mcpCallFiltersHref(filters)).toBe('/mcp-calls');
	});
});

describe('normalizeMcpCallFilters and mcpCallFiltersDirty', () => {
	test('trims token ID and normalizes timestamps', () => {
		const normalized = normalizeMcpCallFilters({
			token: '  tok_1  ',
			tool: 'get_controls',
			outcome: 'forbidden',
			from: ' 2026-12-26T00:00 ',
			to: 'invalid'
		});
		expect(normalized).toEqual({
			token: 'tok_1',
			tool: 'get_controls',
			outcome: 'forbidden',
			from: '2026-12-26T00:00',
			to: ''
		});
	});

	test('ignores surrounding whitespace in token ID when comparing dirty state', () => {
		const draft: McpCallFilters = { ...DEFAULT_MCP_CALL_FILTERS, token: '  tok_1  ' };
		const applied: McpCallFilters = { ...DEFAULT_MCP_CALL_FILTERS, token: 'tok_1' };
		expect(mcpCallFiltersDirty(draft, applied)).toBe(false);
	});

	test('detects changes across every filter field', () => {
		expect(mcpCallFiltersDirty(DEFAULT_MCP_CALL_FILTERS, DEFAULT_MCP_CALL_FILTERS)).toBe(false);
		expect(
			mcpCallFiltersDirty({ ...DEFAULT_MCP_CALL_FILTERS, token: 'tok_1' }, DEFAULT_MCP_CALL_FILTERS)
		).toBe(true);
		expect(
			mcpCallFiltersDirty(
				{ ...DEFAULT_MCP_CALL_FILTERS, tool: 'get_solvency' },
				DEFAULT_MCP_CALL_FILTERS
			)
		).toBe(true);
		expect(
			mcpCallFiltersDirty(
				{ ...DEFAULT_MCP_CALL_FILTERS, outcome: 'failed' },
				DEFAULT_MCP_CALL_FILTERS
			)
		).toBe(true);
		expect(
			mcpCallFiltersDirty(
				{ ...DEFAULT_MCP_CALL_FILTERS, from: '2026-12-26T00:00' },
				DEFAULT_MCP_CALL_FILTERS
			)
		).toBe(true);
		expect(
			mcpCallFiltersDirty(
				{ ...DEFAULT_MCP_CALL_FILTERS, to: '2026-12-26T08:00' },
				DEFAULT_MCP_CALL_FILTERS
			)
		).toBe(true);
		expect(
			mcpCallFiltersDirty(
				{ ...DEFAULT_MCP_CALL_FILTERS, from: '2026-12-25T12:00', to: '2026-12-24T12:00' },
				DEFAULT_MCP_CALL_FILTERS
			)
		).toBe(true);
	});
});

describe('applyMcpCallFilters', () => {
	test('returns normalized filters for ordered or equal ranges and null when inverted', () => {
		expect(
			applyMcpCallFilters({
				token: '  tok_1  ',
				tool: 'get_solvency',
				outcome: 'answered',
				from: '2026-12-24T12:00',
				to: '2026-12-24T12:00'
			})
		).toEqual({
			token: 'tok_1',
			tool: 'get_solvency',
			outcome: 'answered',
			from: '2026-12-24T12:00',
			to: '2026-12-24T12:00'
		});

		expect(
			applyMcpCallFilters({
				...DEFAULT_MCP_CALL_FILTERS,
				from: '2026-12-25T12:00',
				to: '2026-12-24T12:00'
			})
		).toBeNull();
	});
});
