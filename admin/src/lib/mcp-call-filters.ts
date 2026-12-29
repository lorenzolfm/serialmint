import type { McpCallOutcome } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { isInvertedRange, parseUtcMinute } from '#lib/log-filters.ts';
import type { UtcMinute } from '#lib/log-filters.ts';

export const MCP_TOOLS = [
	'get_solvency',
	'get_activity',
	'list_pending_melts',
	'list_keysets',
	'list_crons',
	'list_dead_messages',
	'list_admin_logs',
	'get_controls'
] as const;

export type McpToolName = (typeof MCP_TOOLS)[number];

export type McpCallOutcomeCase = Exclude<McpCallOutcome['kind']['case'], undefined>;
export type McpCallOutcomeFilter = '' | McpCallOutcomeCase;

export const MCP_CALL_OUTCOMES: readonly McpCallOutcomeCase[] = [
	'answered',
	'invalidArguments',
	'refused',
	'forbidden',
	'failed'
];

const MCP_CALL_OUTCOME_MEMBERS = {
	answered: true,
	invalidArguments: true,
	refused: true,
	forbidden: true,
	failed: true
} as const satisfies Readonly<Record<McpCallOutcomeCase, true>>;

declare const APPLIED_MCP_CALL_FILTERS: unique symbol;

export interface McpCallFilters {
	readonly token: string;
	readonly tool: McpToolName | '';
	readonly outcome: McpCallOutcomeFilter;
	readonly from: string;
	readonly to: string;
}

export interface NormalizedMcpCallFilters {
	readonly token: string;
	readonly tool: McpToolName | '';
	readonly outcome: McpCallOutcomeFilter;
	readonly from: UtcMinute | '';
	readonly to: UtcMinute | '';
}

export interface AppliedMcpCallFilters extends NormalizedMcpCallFilters {
	readonly [APPLIED_MCP_CALL_FILTERS]: true;
}

function assert(condition: boolean, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

assert(MCP_TOOLS.length > 0, 'MCP_TOOLS must not be empty');
assert(new Set(MCP_TOOLS).size === MCP_TOOLS.length, 'MCP_TOOLS must not repeat tool names');
assert(
	MCP_CALL_OUTCOMES.length === Object.keys(MCP_CALL_OUTCOME_MEMBERS).length,
	'MCP_CALL_OUTCOMES must list every McpCallOutcome variant'
);
assert(
	new Set(MCP_CALL_OUTCOMES).size === MCP_CALL_OUTCOMES.length,
	'MCP_CALL_OUTCOMES must not repeat variants'
);

function buildApplied(normalized: NormalizedMcpCallFilters): AppliedMcpCallFilters {
	assert(
		!isInvertedRange(normalized.from, normalized.to),
		'applied MCP call filters cannot have an inverted range'
	);
	assert(normalized.token === normalized.token.trim(), 'applied token ID must be trimmed');
	return normalized as AppliedMcpCallFilters;
}

export const DEFAULT_MCP_CALL_FILTERS: AppliedMcpCallFilters = buildApplied({
	token: '',
	tool: '',
	outcome: '',
	from: '',
	to: ''
});

function parseTool(raw: string | null): McpToolName | '' {
	if (raw === null) return '';
	return MCP_TOOLS.find((tool) => tool === raw) ?? '';
}

function parseOutcome(raw: string | null): McpCallOutcomeFilter {
	if (raw === null) return '';
	return MCP_CALL_OUTCOMES.find((outcome) => outcome === raw) ?? '';
}

export function normalizeMcpCallFilters(filters: McpCallFilters): NormalizedMcpCallFilters {
	const normalized: NormalizedMcpCallFilters = {
		token: filters.token.trim(),
		tool: parseTool(filters.tool),
		outcome: parseOutcome(filters.outcome),
		from: parseUtcMinute(filters.from),
		to: parseUtcMinute(filters.to)
	};
	assert(normalized.token === normalized.token.trim(), 'normalized token ID must be trimmed');
	return normalized;
}

export function applyMcpCallFilters(filters: McpCallFilters): AppliedMcpCallFilters | null {
	const normalized = normalizeMcpCallFilters(filters);
	if (isInvertedRange(normalized.from, normalized.to)) return null;
	return buildApplied(normalized);
}

export function parseMcpCallFilters(params: Pick<URLSearchParams, 'get'>): AppliedMcpCallFilters {
	const parsedFrom = parseUtcMinute(params.get('from'));
	const parsedTo = parseUtcMinute(params.get('to'));
	const ordered = parsedFrom === '' || parsedTo === '' || parsedFrom <= parsedTo;
	const from = ordered ? parsedFrom : '';
	const to = ordered ? parsedTo : '';
	return buildApplied({
		token: (params.get('token') ?? '').trim(),
		tool: parseTool(params.get('tool')),
		outcome: parseOutcome(params.get('outcome')),
		from,
		to
	});
}

export function serializeMcpCallFilters(filters: McpCallFilters): URLSearchParams {
	const normalized = normalizeMcpCallFilters(filters);
	const params = new URLSearchParams();
	if (normalized.token !== '') params.set('token', normalized.token);
	if (normalized.tool !== '') params.set('tool', normalized.tool);
	if (normalized.outcome !== '') params.set('outcome', normalized.outcome);
	const ordered =
		normalized.from === '' || normalized.to === '' || normalized.from <= normalized.to;
	if (ordered) {
		if (normalized.from !== '') params.set('from', normalized.from);
		if (normalized.to !== '') params.set('to', normalized.to);
	}
	assert(
		!isInvertedRange(params.get('from') ?? '', params.get('to') ?? ''),
		'serialized MCP call filters cannot have an inverted range'
	);
	return params;
}

export function mcpCallFiltersHref(filters: McpCallFilters): '/mcp-calls' | `/mcp-calls?${string}` {
	const query = serializeMcpCallFilters(filters).toString();
	const href: '/mcp-calls' | `/mcp-calls?${string}` =
		query === '' ? '/mcp-calls' : `/mcp-calls?${query}`;
	assert(href === '/mcp-calls' || href.startsWith('/mcp-calls?'), 'href must target /mcp-calls');
	assert(!href.endsWith('?'), 'href must not end with an empty query delimiter');
	return href;
}

export function mcpCallFiltersDirty(draft: McpCallFilters, applied: McpCallFilters): boolean {
	const a = normalizeMcpCallFilters(draft);
	const b = normalizeMcpCallFilters(applied);
	return (
		a.token !== b.token ||
		a.tool !== b.tool ||
		a.outcome !== b.outcome ||
		a.from !== b.from ||
		a.to !== b.to
	);
}
