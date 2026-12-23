import { create } from '@bufbuild/protobuf';
import type { MessageInitShape } from '@bufbuild/protobuf';
import { expect, test } from 'vitest';
import { GetSolvencyResponseSchema } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { owed, verdictOf } from '#lib/solvency.ts';

type Report = Exclude<MessageInitShape<typeof GetSolvencyResponseSchema>, { $typeName: string }>;

function report(change: Report) {
	const healthy: Report = {
		totalOutstandingSatoshis: 900n,
		paidUnmintedSatoshis: 100n,
		totalLiabilitiesSatoshis: 1000n,
		evaluation: { totalReservesSatoshis: 1500n, solvent: true }
	};
	return create(GetSolvencyResponseSchema, { ...healthy, ...change });
}

test('reserves past the liabilities are solvent, with the surplus', () => {
	expect(verdictOf(report({}))).toMatchObject({
		tone: 'good',
		text: 'The mint holds 500 sat more than it owes.'
	});
});

test('a shortfall that closing channels cover is a warning', () => {
	const evaluation = {
		totalReservesSatoshis: 700n,
		solvent: true,
		deficitSatoshis: 300n,
		limbo: { channelLimboSatoshis: 400n, uncoveredDeficitSatoshis: 0n }
	};
	expect(verdictOf(report({ evaluation })).tone).toBe('warn');
});

test('an uncovered shortfall is insolvent and says how much is missing', () => {
	const evaluation = {
		totalReservesSatoshis: 700n,
		solvent: false,
		deficitSatoshis: 300n,
		limbo: { channelLimboSatoshis: 100n, uncoveredDeficitSatoshis: 200n }
	};
	const verdict = verdictOf(report({ evaluation }));
	expect(verdict.tone).toBe('bad');
	expect(verdict.text).toContain('300 sat short');
	expect(verdict.text).toContain('200 sat uncovered');
});

test('without reserves the verdict is unknown, never solvent', () => {
	const blind = report({ evaluation: undefined, totalLiabilitiesSatoshis: undefined });
	expect(verdictOf(blind).title).toBe('Solvency unknown');
	expect(owed(blind)).toBe(1000n);
});

test('a ledger anomaly outranks a healthy balance', () => {
	const broken = report({ ledgerAnomalies: [{ keysetId: '00aa', excessSpentSatoshis: 1n }] });
	expect(verdictOf(broken).tone).toBe('bad');
});
