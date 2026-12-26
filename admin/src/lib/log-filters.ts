import type { Method } from '#lib/api/client.ts';
import { utcTimestamp } from '#lib/format.ts';
import { METHODS, isReadOnly } from '#lib/permissions.ts';

export type LogResult = 'any' | 'ok' | 'failed';

export interface LogFilters {
	readonly method: Method | '';
	readonly admin: string;
	readonly result: LogResult;
	readonly from: string;
	readonly to: string;
	readonly changesOnly: boolean;
}

export const DEFAULT_LOG_FILTERS: LogFilters = {
	method: '',
	admin: '',
	result: 'any',
	from: '',
	to: '',
	changesOnly: true
};

const METHOD_SET = new Set<string>(METHODS);

function parseMethod(raw: string | null): Method | '' {
	return raw !== null && METHOD_SET.has(raw) ? (raw as Method) : '';
}

function parseResult(raw: string | null): LogResult {
	return raw === 'ok' || raw === 'failed' || raw === 'any' ? raw : 'any';
}

function parseTime(raw: string | null): string {
	if (raw === null) return '';
	const trimmed = raw.trim();
	return utcTimestamp(trimmed) === null ? '' : trimmed;
}

function parseChangesOnly(raw: string | null): boolean {
	return raw !== 'false' && raw !== '0';
}

export function normalizeLogFilters(filters: LogFilters): LogFilters {
	const method = METHOD_SET.has(filters.method) ? filters.method : '';
	const readOnly = method !== '' && isReadOnly(method);
	return {
		method,
		admin: filters.admin.trim(),
		result: parseResult(filters.result),
		from: parseTime(filters.from),
		to: parseTime(filters.to),
		changesOnly: readOnly ? false : filters.changesOnly
	};
}

export function parseLogFilters(params: Pick<URLSearchParams, 'get'>): LogFilters {
	return {
		method: parseMethod(params.get('method')),
		admin: (params.get('admin') ?? '').trim(),
		result: parseResult(params.get('result')),
		from: parseTime(params.get('from')),
		to: parseTime(params.get('to')),
		changesOnly: parseChangesOnly(params.get('changesOnly'))
	};
}

export function serializeLogFilters(filters: LogFilters): URLSearchParams {
	const normalized = normalizeLogFilters(filters);
	const params = new URLSearchParams();
	if (normalized.method !== '') params.set('method', normalized.method);
	if (normalized.admin !== '') params.set('admin', normalized.admin);
	if (normalized.result !== 'any') params.set('result', normalized.result);
	if (normalized.from !== '') params.set('from', normalized.from);
	if (normalized.to !== '') params.set('to', normalized.to);
	const readOnly = normalized.method !== '' && isReadOnly(normalized.method);
	if (!readOnly && !normalized.changesOnly) params.set('changesOnly', 'false');
	return params;
}

export function logFiltersHref(filters: LogFilters): '/logs' | `/logs?${string}` {
	const query = serializeLogFilters(filters).toString();
	return query === '' ? '/logs' : `/logs?${query}`;
}

export function logFiltersDirty(draft: LogFilters, applied: LogFilters): boolean {
	const a = normalizeLogFilters(draft);
	const b = normalizeLogFilters(applied);
	return (
		a.method !== b.method ||
		a.admin !== b.admin ||
		a.result !== b.result ||
		a.from !== b.from ||
		a.to !== b.to ||
		a.changesOnly !== b.changesOnly
	);
}
