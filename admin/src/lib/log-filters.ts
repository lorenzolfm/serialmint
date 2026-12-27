import type { Method } from '#lib/api/client.ts';
import { METHODS, isReadOnly } from '#lib/permissions.ts';

export type LogResult = 'any' | 'ok' | 'failed';

export type UtcMinute = `${number}-${number}-${number}T${number}:${number}`;

export interface LogFilters {
	readonly method: Method | '';
	readonly admin: string;
	readonly result: LogResult;
	readonly from: string;
	readonly to: string;
	readonly changesOnly: boolean;
}

export interface NormalizedLogFilters {
	readonly method: Method | '';
	readonly admin: string;
	readonly result: LogResult;
	readonly from: UtcMinute | '';
	readonly to: UtcMinute | '';
	readonly changesOnly: boolean;
}

export const DEFAULT_LOG_FILTERS: NormalizedLogFilters = {
	method: '',
	admin: '',
	result: 'any',
	from: '',
	to: '',
	changesOnly: true
};

const UTC_MINUTE_PATTERN = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})$/;

function assert(condition: boolean, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

function parseMethod(raw: string | null): Method | '' {
	if (raw === null) return '';
	return METHODS.find((method) => method === raw) ?? '';
}

function parseResult(raw: string | null): LogResult {
	return raw === 'ok' || raw === 'failed' || raw === 'any' ? raw : 'any';
}

export function parseUtcMinute(raw: string | null): UtcMinute | '' {
	if (raw === null) return '';
	const trimmed = raw.trim();
	const parts = UTC_MINUTE_PATTERN.exec(trimmed);
	if (parts === null) return '';
	const year = Number(parts[1]);
	const month = Number(parts[2]);
	const day = Number(parts[3]);
	const hour = Number(parts[4]);
	const minute = Number(parts[5]);
	if (year < 1 || month < 1 || month > 12 || day < 1 || day > 31 || hour > 23 || minute > 59) {
		return '';
	}
	const date = new Date(0);
	date.setUTCFullYear(year, month - 1, day);
	date.setUTCHours(hour, minute, 0, 0);
	const exact =
		date.getUTCFullYear() === year &&
		date.getUTCMonth() === month - 1 &&
		date.getUTCDate() === day &&
		date.getUTCHours() === hour &&
		date.getUTCMinutes() === minute;
	return exact ? (trimmed as UtcMinute) : '';
}

function parseChangesOnly(raw: string | null): boolean {
	return raw !== 'false' && raw !== '0';
}

export function isInvertedRange(from: string, to: string): boolean {
	const start = parseUtcMinute(from);
	const end = parseUtcMinute(to);
	return start !== '' && end !== '' && start > end;
}

export function normalizeLogFilters(filters: LogFilters): NormalizedLogFilters {
	const method = parseMethod(filters.method);
	const readOnly = method !== '' && isReadOnly(method);
	const normalized: NormalizedLogFilters = {
		method,
		admin: filters.admin.trim(),
		result: parseResult(filters.result),
		from: parseUtcMinute(filters.from),
		to: parseUtcMinute(filters.to),
		changesOnly: readOnly ? false : filters.changesOnly
	};
	if (normalized.method !== '' && isReadOnly(normalized.method)) {
		assert(!normalized.changesOnly, 'read-only method cannot require changesOnly');
	}
	return normalized;
}

export function parseLogFilters(params: Pick<URLSearchParams, 'get'>): LogFilters {
	const parsedFrom = parseUtcMinute(params.get('from'));
	const parsedTo = parseUtcMinute(params.get('to'));
	const inverted = parsedFrom !== '' && parsedTo !== '' && parsedFrom > parsedTo;
	const from = inverted ? '' : parsedFrom;
	const to = inverted ? '' : parsedTo;
	assert(!isInvertedRange(from, to), 'parsed log filters cannot have an inverted range');
	return {
		method: parseMethod(params.get('method')),
		admin: (params.get('admin') ?? '').trim(),
		result: parseResult(params.get('result')),
		from,
		to,
		changesOnly: parseChangesOnly(params.get('changesOnly'))
	};
}

export function serializeLogFilters(filters: LogFilters): URLSearchParams {
	const normalized = normalizeLogFilters(filters);
	const params = new URLSearchParams();
	if (normalized.method !== '') params.set('method', normalized.method);
	if (normalized.admin !== '') params.set('admin', normalized.admin);
	if (normalized.result !== 'any') params.set('result', normalized.result);
	if (!isInvertedRange(normalized.from, normalized.to)) {
		if (normalized.from !== '') params.set('from', normalized.from);
		if (normalized.to !== '') params.set('to', normalized.to);
	}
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
