import { create } from '@bufbuild/protobuf';
import type { MessageInitShape } from '@bufbuild/protobuf';
import { expect, test } from 'vitest';
import { GetSolvencyResponseSchema } from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { balancedKeysets, owed, verdictOf } from '#lib/solvency.ts';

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
	const verdict = verdictOf(blind);
	expect(verdict).toMatchObject({ tone: 'warn', title: 'Solvency unknown' });
	expect(verdict.text).toContain('could not read its reserves from LND');
	expect(owed(blind)).toBe(1000n);
});

test('channel-only reserves report the channel balance and missing on-chain wallet', () => {
	const partial = report({
		evaluation: undefined,
		totalLiabilitiesSatoshis: undefined,
		channelBalance: { case: 'satoshis', value: 42_000n }
	});
	const verdict = verdictOf(partial);
	expect(verdict).toMatchObject({ tone: 'warn', title: 'Solvency unknown' });
	expect(verdict.text).toContain('42,000 sat');
	expect(verdict.text).toContain('on-chain wallet balance is unavailable');
});

test('a ledger anomaly outranks a healthy balance and names affected keysets', () => {
	const longId = '004e7c109a3b88f29988776655443322';
	const broken = report({
		ledgerAnomalies: [
			{ keysetId: '00aa', excessSpentSatoshis: 1n },
			{ keysetId: longId, excessSpentSatoshis: 45_000n }
		]
	});
	const verdict = verdictOf(broken);
	expect(verdict.tone).toBe('bad');
	expect(verdict.text).toContain('00aa (1 sat excess)');
	expect(verdict.text).toContain('004e7c10…55443322 (45,000 sat excess)');
});

test('a ledger anomaly in many keysets names three and counts the rest', () => {
	const anomalies = (count: number) =>
		report({
			ledgerAnomalies: Array.from({ length: count }, (_, index) => ({
				keysetId: `00a${index}`,
				excessSpentSatoshis: 1n
			}))
		});
	expect(verdictOf(anomalies(3)).text).toContain('00a2 (1 sat excess). Treat');
	expect(verdictOf(anomalies(4)).text).toContain('00a2 (1 sat excess) and 1 more keyset. Treat');
	const many = verdictOf(anomalies(1000)).text;
	expect(many).toContain('00a2 (1 sat excess) and 997 more keysets. Treat');
	expect(many).not.toContain('00a3');
});

test('an overspent keyset is an anomaly and not a balanced keyset', () => {
	const broken = report({
		keysets: [
			{ keysetId: '00aa', issuedSatoshis: 10n, spentSatoshis: 15n, outstandingSatoshis: 0n },
			{ keysetId: '00bb', issuedSatoshis: 10n, spentSatoshis: 4n, outstandingSatoshis: 6n }
		],
		ledgerAnomalies: [
			{ keysetId: '00aa', issuedSatoshis: 10n, spentSatoshis: 15n, excessSpentSatoshis: 5n }
		]
	});
	expect(balancedKeysets(broken).map(({ keysetId }) => keysetId)).toEqual(['00bb']);
});

test('owed prefers totalLiabilitiesSatoshis and falls back to outstanding plus unminted', () => {
	expect(
		owed(
			report({
				totalOutstandingSatoshis: 900n,
				paidUnmintedSatoshis: 100n,
				totalLiabilitiesSatoshis: 1200n
			})
		)
	).toBe(1200n);
	expect(
		owed(
			report({
				totalOutstandingSatoshis: 900n,
				paidUnmintedSatoshis: 250n,
				totalLiabilitiesSatoshis: undefined
			})
		)
	).toBe(1150n);
});
