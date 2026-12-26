import type {
	GetSolvencyResponse,
	KeysetLedgerAnomaly,
	KeysetSolvency,
	SolvencyEvaluation
} from '#lib/gen/serialmint/admin/v1/admin_pb.ts';
import { plural, sats, short } from '#lib/format.ts';

const KEYSETS_NAMED_MAX = 3;

export interface Verdict {
	readonly tone: 'good' | 'warn' | 'bad';
	readonly title: string;
	readonly text: string;
}

function evaluated(evaluation: SolvencyEvaluation, liabilities: bigint): Verdict {
	const { deficitSatoshis: deficit, limbo } = evaluation;
	if (!evaluation.solvent) {
		const uncovered = limbo?.uncoveredDeficitSatoshis ?? deficit;
		return {
			tone: 'bad',
			title: 'Insolvent',
			text:
				uncovered < deficit
					? `The mint is ${sats(deficit)} short. Closing channels will bring back part of it, ` +
						`which leaves ${sats(uncovered)} uncovered.`
					: `The mint owes ${sats(deficit)} more than it holds.`
		};
	}
	if (deficit > 0n) {
		return {
			tone: 'warn',
			title: 'Solvent once channels close',
			text: `Liquid reserves are ${sats(deficit)} short, but closing channels hold enough to cover it.`
		};
	}
	return {
		tone: 'good',
		title: 'Solvent',
		text: `The mint holds ${sats(evaluation.totalReservesSatoshis - liabilities)} more than it owes.`
	};
}

function affected(anomalies: readonly KeysetLedgerAnomaly[]): string {
	const named = anomalies
		.slice(0, KEYSETS_NAMED_MAX)
		.map((one) => `${short(one.keysetId)} (${sats(one.excessSpentSatoshis)} excess)`)
		.join(', ');
	const unnamed = anomalies.length - KEYSETS_NAMED_MAX;
	return unnamed > 0 ? `${named} and ${plural(unnamed, 'more keyset')}` : named;
}

export function verdictOf(report: GetSolvencyResponse): Verdict {
	if (report.ledgerAnomalies.length > 0) {
		return {
			tone: 'bad',
			title: 'The ledger does not add up',
			text:
				`More ecash was spent than issued in ${affected(report.ledgerAnomalies)}. ` +
				'Treat this as an incident.'
		};
	}
	if (report.evaluation === undefined || report.totalLiabilitiesSatoshis === undefined) {
		if (report.channelBalance.case === 'satoshis') {
			return {
				tone: 'warn',
				title: 'Solvency unknown',
				text:
					`Channels hold ${sats(report.channelBalance.value)}, ` +
					'but the on-chain wallet balance is unavailable, so solvency cannot be confirmed.'
			};
		}
		return {
			tone: 'warn',
			title: 'Solvency unknown',
			text: 'The mint could not read its reserves from LND, so nobody can say if they cover its debts.'
		};
	}
	return evaluated(report.evaluation, report.totalLiabilitiesSatoshis);
}

export function balancedKeysets(report: GetSolvencyResponse): readonly KeysetSolvency[] {
	const overspent = new Set(report.ledgerAnomalies.map(({ keysetId }) => keysetId));
	return report.keysets.filter(({ keysetId }) => !overspent.has(keysetId));
}

export function owed(report: GetSolvencyResponse): bigint {
	return (
		report.totalLiabilitiesSatoshis ?? report.totalOutstandingSatoshis + report.paidUnmintedSatoshis
	);
}
