import { describe, expect, test } from 'vitest';
import {
	DEFAULT_LOG_FILTERS,
	isInvertedRange,
	logFiltersDirty,
	logFiltersHref,
	normalizeLogFilters,
	parseLogFilters,
	serializeLogFilters
} from '#lib/log-filters.ts';
import type { LogFilters } from '#lib/log-filters.ts';

describe('parseLogFilters', () => {
	test('returns defaults for empty query parameters', () => {
		expect(parseLogFilters(new URLSearchParams())).toEqual(DEFAULT_LOG_FILTERS);
	});

	test('parses valid values for all six filter fields', () => {
		const params = new URLSearchParams({
			method: 'RotateKeyset',
			admin: '  adm_1234  ',
			result: 'failed',
			from: '2026-12-24T00:00',
			to: '2026-12-24T12:30',
			changesOnly: 'false'
		});
		expect(parseLogFilters(params)).toEqual({
			method: 'RotateKeyset',
			admin: 'adm_1234',
			result: 'failed',
			from: '2026-12-24T00:00',
			to: '2026-12-24T12:30',
			changesOnly: false
		});
	});

	test('ignores unknown methods, invalid results, and malformed timestamps', () => {
		const params = new URLSearchParams({
			method: 'NotARealMethod',
			admin: 'adm_9',
			result: 'maybe',
			from: 'yesterday',
			to: '2026-99-99T99:99',
			changesOnly: '0'
		});
		expect(parseLogFilters(params)).toEqual({
			method: '',
			admin: 'adm_9',
			result: 'any',
			from: '',
			to: '',
			changesOnly: false
		});
	});

	test('treats non-false changesOnly values as true', () => {
		expect(parseLogFilters(new URLSearchParams('changesOnly=true')).changesOnly).toBe(true);
		expect(parseLogFilters(new URLSearchParams('changesOnly=1')).changesOnly).toBe(true);
		expect(parseLogFilters(new URLSearchParams('changesOnly=yes')).changesOnly).toBe(true);
	});

	test('rejects non-datetime-local, calendar-rollover, sub-minute, and year-0 timestamps', () => {
		const rejected = [
			'2026-12-24',
			'2026-02-31T00:00',
			'2026-02-29T00:00',
			'2026-04-31T12:00',
			'0000-01-01T00:00',
			'2026-12-24T12:00:30',
			'2026-12-24 12:00',
			'1',
			'0'
		];
		for (const raw of rejected) {
			const parsed = parseLogFilters(new URLSearchParams({ from: raw, to: raw }));
			expect(parsed.from, raw).toBe('');
			expect(parsed.to, raw).toBe('');
		}
		const accepted = parseLogFilters(
			new URLSearchParams({ from: '0001-01-01T00:00', to: '2024-02-29T23:59' })
		);
		expect(accepted.from).toBe('0001-01-01T00:00');
		expect(accepted.to).toBe('2024-02-29T23:59');
	});

	test('drops inverted time ranges while keeping equal bounds', () => {
		const inverted = parseLogFilters(
			new URLSearchParams({ from: '2026-12-25T12:00', to: '2026-12-24T12:00' })
		);
		expect(inverted.from).toBe('');
		expect(inverted.to).toBe('');

		const equal = parseLogFilters(
			new URLSearchParams({ from: '2026-12-24T12:00', to: '2026-12-24T12:00' })
		);
		expect(equal.from).toBe('2026-12-24T12:00');
		expect(equal.to).toBe('2026-12-24T12:00');
	});
});

describe('serializeLogFilters and logFiltersHref', () => {
	test('omits all default values', () => {
		expect(serializeLogFilters(DEFAULT_LOG_FILTERS).toString()).toBe('');
		expect(logFiltersHref(DEFAULT_LOG_FILTERS)).toBe('/logs');
	});

	test('serializes non-default values and trims admin ID', () => {
		const filters: LogFilters = {
			method: 'GrantPermission',
			admin: ' adm_abc ',
			result: 'ok',
			from: '2026-12-25T01:00',
			to: '2026-12-25T02:00',
			changesOnly: false
		};
		const params = serializeLogFilters(filters);
		expect(params.get('method')).toBe('GrantPermission');
		expect(params.get('admin')).toBe('adm_abc');
		expect(params.get('result')).toBe('ok');
		expect(params.get('from')).toBe('2026-12-25T01:00');
		expect(params.get('to')).toBe('2026-12-25T02:00');
		expect(params.get('changesOnly')).toBe('false');
		expect(parseLogFilters(params)).toEqual({ ...filters, admin: 'adm_abc' });
	});

	test('omits changesOnly when a read-only method is selected', () => {
		const filters: LogFilters = {
			...DEFAULT_LOG_FILTERS,
			method: 'GetSolvency',
			changesOnly: true
		};
		expect(serializeLogFilters(filters).toString()).toBe('method=GetSolvency');
		expect(logFiltersHref(filters)).toBe('/logs?method=GetSolvency');
	});

	test('omits inverted time bounds when serializing', () => {
		const filters: LogFilters = {
			...DEFAULT_LOG_FILTERS,
			from: '2026-12-25T12:00',
			to: '2026-12-24T12:00'
		};
		expect(serializeLogFilters(filters).toString()).toBe('');
		expect(logFiltersHref(filters)).toBe('/logs');
	});
});

describe('normalizeLogFilters and logFiltersDirty', () => {
	test('forces effective changesOnly to false for read-only methods', () => {
		const normalized = normalizeLogFilters({
			...DEFAULT_LOG_FILTERS,
			method: 'ListKeysets',
			changesOnly: true
		});
		expect(normalized.changesOnly).toBe(false);
	});

	test('preserves changesOnly for mutation methods and empty method', () => {
		expect(
			normalizeLogFilters({ ...DEFAULT_LOG_FILTERS, method: 'SetControls', changesOnly: true })
				.changesOnly
		).toBe(true);
		expect(
			normalizeLogFilters({ ...DEFAULT_LOG_FILTERS, method: '', changesOnly: false }).changesOnly
		).toBe(false);
	});

	test('treats read-only method with changesOnly true or false as equal', () => {
		const draft: LogFilters = { ...DEFAULT_LOG_FILTERS, method: 'GetSolvency', changesOnly: true };
		const applied: LogFilters = {
			...DEFAULT_LOG_FILTERS,
			method: 'GetSolvency',
			changesOnly: false
		};
		expect(logFiltersDirty(draft, applied)).toBe(false);
	});

	test('ignores surrounding whitespace in admin ID when comparing dirty state', () => {
		const draft: LogFilters = { ...DEFAULT_LOG_FILTERS, admin: '  adm_1  ' };
		const applied: LogFilters = { ...DEFAULT_LOG_FILTERS, admin: 'adm_1' };
		expect(logFiltersDirty(draft, applied)).toBe(false);
	});

	test('detects changes across every filter field', () => {
		expect(logFiltersDirty(DEFAULT_LOG_FILTERS, DEFAULT_LOG_FILTERS)).toBe(false);
		expect(
			logFiltersDirty({ ...DEFAULT_LOG_FILTERS, method: 'RotateKeyset' }, DEFAULT_LOG_FILTERS)
		).toBe(true);
		expect(logFiltersDirty({ ...DEFAULT_LOG_FILTERS, admin: 'adm_1' }, DEFAULT_LOG_FILTERS)).toBe(
			true
		);
		expect(logFiltersDirty({ ...DEFAULT_LOG_FILTERS, result: 'failed' }, DEFAULT_LOG_FILTERS)).toBe(
			true
		);
		expect(
			logFiltersDirty({ ...DEFAULT_LOG_FILTERS, from: '2026-12-26T00:00' }, DEFAULT_LOG_FILTERS)
		).toBe(true);
		expect(
			logFiltersDirty({ ...DEFAULT_LOG_FILTERS, to: '2026-12-26T08:00' }, DEFAULT_LOG_FILTERS)
		).toBe(true);
		expect(
			logFiltersDirty({ ...DEFAULT_LOG_FILTERS, changesOnly: false }, DEFAULT_LOG_FILTERS)
		).toBe(true);
		expect(
			logFiltersDirty(
				{ ...DEFAULT_LOG_FILTERS, from: '2026-12-25T12:00', to: '2026-12-24T12:00' },
				DEFAULT_LOG_FILTERS
			)
		).toBe(true);
	});

	test('detects inverted UTC minute ranges', () => {
		expect(isInvertedRange('2026-12-25T12:00', '2026-12-24T12:00')).toBe(true);
		expect(isInvertedRange('2026-12-24T12:00', '2026-12-24T12:00')).toBe(false);
		expect(isInvertedRange('2026-12-24T12:00', '2026-12-25T12:00')).toBe(false);
		expect(isInvertedRange('2026-12-25T12:00', '')).toBe(false);
	});
});
