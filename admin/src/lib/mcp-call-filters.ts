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

export const DEFAULT_MCP_CALL_FILTERS: NormalizedMcpCallFilters = {
	token: '',
	tool: '',
	outcome: '',
	from: '',
	to: ''
};

function assert(condition: boolean, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

function parseTool(raw: string | null): McpToolName | '' {
	if (raw === null) return '';
	return MCP_TOOLS.find((tool) => tool === raw) ?? '';
}

function parseOutcome(raw: string | null): McpCallOutcomeFilter {
	if (raw === null) return '';
	return MCP_CALL_OUTCOMES.find((outcome) => outcome === raw) ?? '';
}

export function normalizeMcpCallFilters(filters: McpCallFilters): NormalizedMcpCallFilters {
	return {
		token: filters.token.trim(),
		tool: parseTool(filters.tool),
		outcome: parseOutcome(filters.outcome),
		from: parseUtcMinute(filters.from),
		to: parseUtcMinute(filters.to)
	};
}

export function parseMcpCallFilters(params: Pick<URLSearchParams, 'get'>): McpCallFilters {
	const parsedFrom = parseUtcMinute(params.get('from'));
	const parsedTo = parseUtcMinute(params.get('to'));
	const inverted = parsedFrom !== '' && parsedTo !== '' && parsedFrom > parsedTo;
	const from = inverted ? '' : parsedFrom;
	const to = inverted ? '' : parsedTo;
	assert(!isInvertedRange(from, to), 'parsed MCP call filters cannot have an inverted range');
	return {
		token: (params.get('token') ?? '').trim(),
		tool: parseTool(params.get('tool')),
		outcome: parseOutcome(params.get('outcome')),
		from,
		to
	};
}

export function serializeMcpCallFilters(filters: McpCallFilters): URLSearchParams {
	const normalized = normalizeMcpCallFilters(filters);
	const params = new URLSearchParams();
	if (normalized.token !== '') params.set('token', normalized.token);
	if (normalized.tool !== '') params.set('tool', normalized.tool);
	if (normalized.outcome !== '') params.set('outcome', normalized.outcome);
	if (!isInvertedRange(normalized.from, normalized.to)) {
		if (normalized.from !== '') params.set('from', normalized.from);
		if (normalized.to !== '') params.set('to', normalized.to);
	}
	return params;
}

export function mcpCallFiltersHref(filters: McpCallFilters): '/mcp-calls' | `/mcp-calls?${string}` {
	const query = serializeMcpCallFilters(filters).toString();
	return query === '' ? '/mcp-calls' : `/mcp-calls?${query}`;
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
